//! What the plugin sees: environment, controller and view of WebView2. As much of them as a plugin's
//! window needs. The methods that are missing here say that they are not there, see com.rs.
//!
//! Handlers of the plugin run only on the thread of its window, and never while one of our locks is
//! held: they call us again.

use crate::announce::{Place, State};
use crate::com::{
    Answer, Com, INVALID, Kind, NOT_FOUND, NOT_IMPLEMENTED, OK, POINTER, Raw, data, data_of, make,
    put,
};
use crate::http::{self, Request};
use crate::page::{self, Said, quoted};
use crate::win::{self, Door, Rect, Window};
use crate::{ours, serve, slots};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::net::TcpListener;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;
use std::{env, fs};

type Text = *const u16;
type Out<T> = *mut T;

const VERSION: &str = "131.0.2903.40";
const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
/// Of an answer of the plugin.
const MOST: usize = 256 << 20;
/// For an answer that it gives later.
const PATIENCE: Duration = Duration::from_secs(30);
/// Messages to a page that does not come. Then the oldest go.
const WAITING: usize = 20_000;
/// Is the window still where it was? In milliseconds.
const LOOK: u32 = 300;

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// For all threads.
#[derive(Default)]
struct Net {
    document: u64,
    /// For the page, as JSON.
    waiting: Vec<String>,
    first: Vec<(i64, String)>,
    source: String,
    /// of NavigateToString
    html: Option<String>,
    next: i64,
}

/// Only for the thread of the window.
struct Ui {
    /// The view as the plugin has it, without a count. 0: it is gone.
    me: usize,
    handlers: HashMap<&'static str, Vec<(i64, Com)>>,
    filters: Vec<String>,
    results: HashMap<u64, Com>,
    /// Host, and a folder of Windows.
    hosts: Vec<(String, String)>,
    parent: Window,
    bounds: Rect,
    visible: bool,
    zoom: f64,
    /// Changes when the page must be opened again.
    number: u32,
    agent: String,
}

pub struct View {
    net: Mutex<Net>,
    woke: Condvar,
    ui: Mutex<Ui>,
    door: Door,
    closed: AtomicBool,
    port: u16,
    key: String,
}

/// An answer for the browser.
pub struct Got {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Of the page that asks.
    pub origin: String,
}

impl View {
    fn new(parent: Window) -> Option<Arc<View>> {
        let door = TcpListener::bind("127.0.0.1:0").ok()?;
        let view = Arc::new(View {
            net: Mutex::default(),
            woke: Condvar::new(),
            ui: Mutex::new(Ui {
                me: 0,
                handlers: HashMap::new(),
                filters: Vec::new(),
                results: HashMap::new(),
                hosts: Vec::new(),
                parent,
                bounds: Rect::default(),
                visible: true,
                zoom: 1.0,
                number: 0,
                agent: AGENT.into(),
            }),
            door: Door::new(),
            closed: AtomicBool::new(false),
            port: door.local_addr().ok()?.port(),
            key: key(),
        });
        lock(&view.net).source = "about:blank".into();
        lock(&VIEWS).push(Arc::downgrade(&view));
        view.door.every(LOOK, announce);
        serve::begin(view.clone(), door);
        Some(view)
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Is this still the document that the browser shows?
    pub fn is_now(&self, number: u64) -> bool {
        !self.is_closed() && lock(&self.net).document == number
    }

    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.woke.notify_all();
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port)); // the door looks up
        let old = {
            let mut ui = lock(&self.ui);
            let handlers = std::mem::take(&mut ui.handlers);
            (handlers, std::mem::take(&mut ui.results))
        };
        drop(old); // may call us
        self.door.close();
        announce();
    }

    /// The plugin's handlers for `event`.
    fn fire(&self, event: &str, args: &Com) {
        let (me, all) = {
            let ui = lock(&self.ui);
            let all = ui.handlers.get(event).cloned().unwrap_or_default();
            // SAFETY: it lives as long as `me` is not 0, and this is its thread
            (unsafe { Com::of(ui.me as Raw) }, all)
        };
        let Some(me) = me else { return };
        for (_, handler) in all {
            // SAFETY: it came with add_ of this event
            unsafe { handler.invoke(me.raw(), args.raw()) };
        }
    }

    fn tell(&self, message: String) {
        let mut net = lock(&self.net);
        if net.waiting.len() >= WAITING {
            net.waiting.drain(..WAITING / 2);
        }
        net.waiting.push(message);
        self.woke.notify_all();
    }

    /// What the page of this document has not heard yet. None: it is not the one of now.
    pub fn wait(&self, number: u64, most: Duration) -> Option<Vec<String>> {
        let net = lock(&self.net);
        let goes_on =
            |net: &mut Net| !self.is_closed() && net.document == number && net.waiting.is_empty();
        let waited = self.woke.wait_timeout_while(net, most, goes_on);
        let (mut net, _) = waited.unwrap_or_else(PoisonError::into_inner);
        (!self.is_closed() && net.document == number).then(|| std::mem::take(&mut net.waiting))
    }

    fn origin(&self) -> String {
        let net = lock(&self.net);
        page::split(&net.source).map_or(String::new(), |(origin, _)| origin.to_owned())
    }

    pub fn script(&self, number: u64) -> String {
        let hosts: Vec<_> = {
            let ui = lock(&self.ui);
            let hosts = ui.hosts.iter().map(|(host, _)| host);
            hosts
                .flat_map(|h| [format!("https://{h}"), format!("http://{h}")])
                .collect()
        };
        let origin = self.origin();
        let net = lock(&self.net);
        let first: Vec<_> = net.first.iter().map(|(_, text)| text.clone()).collect();
        page::script(number, &origin, &hosts, &first)
    }

    /// The browser wants a page. None: the plugin does not want it to go there.
    pub fn new_document(&self, path: &str) -> Option<u64> {
        let uri = match &*lock(&self.net) {
            net if net.html.is_some() && path == "/" => net.source.clone(),
            net => {
                let origin = page::split(&net.source).map_or("", |(origin, _)| origin);
                page::address(origin, path)
            }
        };
        let mut number = None;
        self.door.on(|| {
            if self.is_closed() || !self.may_go(&uri) {
                return;
            }
            let old = std::mem::take(&mut lock(&self.ui).results);
            drop(old); // may call us
            {
                let mut net = lock(&self.net);
                net.document += 1;
                net.waiting.clear();
                net.source = uri;
                number = Some(net.document);
                self.woke.notify_all();
            }
            self.fire("ContentLoading", &make(&LOADING, ()));
        });
        number
    }

    fn may_go(&self, uri: &str) -> bool {
        let args = make(
            &STARTING,
            Starting {
                uri: uri.into(),
                refused: Cell::new(false),
            },
        );
        self.fire("NavigationStarting", &args);
        // SAFETY: we made it
        !unsafe { data::<Starting>(args.raw()) }.refused.get()
    }

    fn go(self: &Arc<Self>, uri: String, html: Option<String>) {
        {
            let mut net = lock(&self.net);
            (net.source, net.html) = (uri.clone(), html.clone());
        }
        let is_ours = html.is_some() || {
            let ui = lock(&self.ui);
            let host = page::split(&uri).and_then(|(o, _)| o.split_once("://"));
            uri.starts_with("file://")
                || ui.filters.iter().any(|f| page::matches(f, &uri))
                || host.is_some_and(|(_, h)| ui.hosts.iter().any(|(own, _)| own == h))
        };
        if !is_ours {
            // a page of the internet: the user's browser is the right place
            let view = self.clone();
            self.door.later(move || {
                if !view.is_closed() && view.may_go(&uri) {
                    win::browse(&uri);
                }
            });
            return;
        }
        let path = match html {
            Some(_) => "/".into(),
            None => page::path(&uri),
        };
        lock(&self.ui).number += 1;
        self.tell(format!("{{\"kind\":\"go\",\"path\":{}}}", quoted(&path)));
        announce();
    }

    /// From the page.
    pub fn said(&self, number: u64, all: Vec<Said>) {
        if !self.is_now(number) {
            return;
        }
        let from = lock(&self.net).source.clone();
        self.door.on(move || {
            for one in all {
                if self.is_closed() {
                    return;
                }
                match one {
                    Said::Json(json) => self.heard(&from, json, None),
                    Said::Text(text) => self.heard(&from, quoted(&text), Some(text)),
                    Said::Result(id, json) => {
                        let handler = lock(&self.ui).results.remove(&id);
                        if let Some(handler) = handler {
                            // SAFETY: of ExecuteScript. Its answer: a number and a text
                            win::with_text(&json, |text| unsafe {
                                handler.invoke(null_mut(), text as Raw)
                            });
                        }
                    }
                    Said::Ready => self.fire("DOMContentLoaded", &make(&READY, ())),
                    Said::Loaded => self.fire("NavigationCompleted", &make(&COMPLETED, ())),
                }
            }
        });
    }

    fn heard(&self, from: &str, json: String, text: Option<String>) {
        let from = from.to_owned();
        self.fire(
            "WebMessageReceived",
            &make(&MESSAGE, Message { from, json, text }),
        );
    }

    /// What the plugin serves at this path. None: nothing.
    pub fn get(&self, request: Request) -> Option<Got> {
        let origin = self.origin();
        let html = lock(&self.net).html.clone();
        if let Some(html) = html.filter(|_| request.path == "/") {
            return Some(Got {
                status: 200,
                headers: vec![("Content-Type".into(), "text/html; charset=utf-8".into())],
                body: html.into_bytes(),
                origin,
            });
        }
        let uri = page::address(&origin, &request.path);
        self.ask(&uri, &origin, request).or_else(|| {
            let path = self.file(&uri)?;
            let body = fs::read(&path).ok()?;
            let kind = page::kind(&path.to_string_lossy()).to_owned();
            Some(Got {
                status: 200,
                headers: vec![("Content-Type".into(), kind)],
                body,
                origin,
            })
        })
    }

    /// Its handler for WebResourceRequested.
    fn ask(&self, uri: &str, origin: &str, request: Request) -> Option<Got> {
        let wants = |ui: &Ui| {
            ui.handlers
                .get("WebResourceRequested")
                .is_some_and(|all| !all.is_empty())
                && ui.filters.iter().any(|f| page::matches(f, uri))
        };
        if !wants(&lock(&self.ui)) {
            return None;
        }
        let is_page = request.is_page();
        let mut headers = request.headers;
        headers.retain(|(n, _)| {
            !["host", "referer"]
                .iter()
                .any(|x| x.eq_ignore_ascii_case(n))
        });
        for (name, value) in &mut headers {
            if name.eq_ignore_ascii_case("origin") {
                *value = origin.into();
            }
        }
        let later = Arc::new(Later::default());
        let mut args = None;
        let own = later.clone();
        self.door.on(|| {
            let asked = Asked {
                uri: uri.into(),
                method: request.method,
                headers: make(&ASKED_HEADERS, RefCell::new(headers)),
                body: RefCell::new(match request.body.is_empty() {
                    true => None,
                    false => win::stream(&request.body),
                }),
            };
            let asks = make(
                &ASKS,
                Asks {
                    request: make(&ASKED, asked),
                    answer: RefCell::new(None),
                    is_page,
                    later: own,
                },
            );
            self.fire("WebResourceRequested", &asks);
            args = Some(asks);
        });
        later.wait();
        let (mut got, args) = (None, args?);
        // `args` goes on its thread too
        self.door.on(|| {
            let args = args;
            // SAFETY: we made it
            let asks = unsafe { data::<Asks>(args.raw()) };
            let answer = asks.answer.borrow().clone();
            // SAFETY: a COM object of the plugin
            let answer = answer
                .as_ref()
                .and_then(|a| unsafe { data_of::<Reply>(a, &REPLY) });
            got = answer.map(|reply| {
                let headers = reply.headers.clone();
                // SAFETY: ours, and IStream is what a response has
                let headers = unsafe { data::<Headers>(headers.raw()) }.borrow().clone();
                let body = reply.body.borrow().clone();
                Got {
                    status: reply.status.get().clamp(200, 599) as u16,
                    headers,
                    body: body.map_or_else(Vec::new, |b| unsafe { win::read(&b, MOST) }),
                    origin: origin.into(),
                }
            });
        });
        got
    }

    /// In a folder that the plugin has given, or beside its own page.
    fn file(&self, uri: &str) -> Option<PathBuf> {
        let (origin, path) = page::split(uri)?;
        let (_, host) = origin.split_once("://")?;
        let (folder, rest) = if origin == "file://" {
            let source = page::path(&lock(&self.net).source);
            let source = source.split('?').next().unwrap_or_default();
            let folder = &source[..source.rfind('/')? + 1];
            let folder_now = page::unescaped(folder);
            (
                folder_now.trim_start_matches('/').to_owned(),
                path.strip_prefix(folder)?.to_owned(),
            )
        } else {
            let ui = lock(&self.ui);
            let mut hosts = ui.hosts.iter();
            let (_, folder) = hosts.find(|(own, _)| own.eq_ignore_ascii_case(host))?;
            (folder.clone(), path.to_owned())
        };
        let mut file = PathBuf::from(folder);
        file.extend(page::below(&rest)?);
        if file.is_dir() {
            file.push("index.html");
        }
        Some(file)
    }

    /// None: nobody can see it.
    fn place(&self) -> Option<Place> {
        let path = {
            let net = lock(&self.net);
            match net.html {
                Some(_) => "/".into(),
                None => page::path(&net.source),
            }
        };
        let ui = lock(&self.ui);
        if self.is_closed() || !ui.visible || ui.number == 0 || !win::is_visible(ui.parent) {
            return None;
        }
        let at = win::on_screen(ui.parent, ui.bounds)?;
        let (width, height) = (at.right - at.left, at.bottom - at.top);
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(Place {
            port: self.port,
            key: self.key.clone(),
            number: ui.number,
            state: match win::is_covered(ui.parent, at) {
                true => State::Covered,
                false => State::Open,
            },
            x: at.left,
            y: at.top,
            width,
            height,
            scale: win::scale(ui.parent) * ui.zoom,
            path,
        })
    }
}

/// Of this process. Each one has its own random start.
fn key() -> String {
    use std::hash::{BuildHasher, RandomState};
    let part = || RandomState::new().hash_one(std::process::id());
    format!("{:016x}{:016x}", part(), part())
}

static VIEWS: Mutex<Vec<Weak<View>>> = Mutex::new(Vec::new());
static SAID: Mutex<String> = Mutex::new(String::new());
static CANNOT: AtomicBool = AtomicBool::new(false);

/// Where the page is now, into the file for Push Manager. Only on the thread of the window.
fn announce() {
    let Some(path) = env::var_os("PUSH_HACK_VIEW") else {
        return;
    };
    let all: Vec<_> = {
        let mut all = lock(&VIEWS);
        all.retain(|view| view.strong_count() > 0);
        all.iter().filter_map(Weak::upgrade).collect()
    };
    // the newest one is on top
    let mut text = all
        .iter()
        .rev()
        .find_map(|view| view.place())
        .map(|place| place.text());
    if text.is_none() && all.is_empty() && CANNOT.load(Ordering::Relaxed) {
        let none = Place {
            port: 0,
            key: "-".into(),
            number: 0,
            state: State::Cannot,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            scale: 1.0,
            path: "/".into(),
        };
        text = Some(none.text());
    }
    let text = text.unwrap_or_default();
    let mut said = lock(&SAID);
    if *said == text {
        return;
    }
    // Z: is / of the Push
    let path = format!("Z:{}", path.to_string_lossy());
    let new = format!("{path}.new");
    if fs::write(&new, &text)
        .and_then(|()| fs::rename(&new, &path))
        .is_ok()
    {
        *said = text;
    }
}

// ── Objects ──

struct Starting {
    uri: String,
    refused: Cell<bool>,
}

struct Message {
    from: String,
    json: String,
    /// None: it was no text
    text: Option<String>,
}

type Headers = RefCell<Vec<(String, String)>>;

struct Asked {
    uri: String,
    method: String,
    headers: Com,
    body: RefCell<Option<Com>>,
}

struct Reply {
    body: RefCell<Option<Com>>,
    status: Cell<i32>,
    why: RefCell<String>,
    headers: Com,
}

struct Asks {
    request: Com,
    answer: RefCell<Option<Com>>,
    is_page: bool,
    later: Arc<Later>,
}

struct Walk {
    headers: Vec<(String, String)>,
    at: Cell<usize>,
}

/// Deferrals that are not complete.
#[derive(Default)]
struct Later {
    open: Mutex<u32>,
    done: Condvar,
}

impl Later {
    fn wait(&self) {
        let open = lock(&self.open);
        let _ = self.done.wait_timeout_while(open, PATIENCE, |n| *n > 0);
    }
}

struct Deferral {
    later: Arc<Later>,
    done: Cell<bool>,
}

impl Deferral {
    fn complete(&self) {
        if !self.done.replace(true) {
            *lock(&self.later.open) -= 1;
            self.later.done.notify_all();
        }
    }
}

impl Drop for Deferral {
    fn drop(&mut self) {
        self.complete();
    }
}

struct Environment {
    folder: String,
}

/// The view as the plugin has it.
struct Mine(Arc<View>);

impl Drop for Mine {
    fn drop(&mut self) {
        lock(&self.0.ui).me = 0;
        self.0.close();
    }
}

struct Controller {
    view: Arc<View>,
    /// None after Close.
    web: RefCell<Option<Com>>,
}

macro_rules! kinds {
    ($($kind:ident: $data:ty = $names:ident { $($ours:tt)* })*) => {
        $(static $kind: LazyLock<Kind> = LazyLock::new(|| Kind::new::<$data>(&slots::$names, ours!($($ours)*)));)*
    };
}

kinds! {
    ENVIRONMENT: Environment = ENVIRONMENT {
        "CreateCoreWebView2Controller" => controller,
        "CreateCoreWebView2ControllerWithOptions" => controller_with,
        "CreateCoreWebView2ControllerOptions" => options,
        "CreateCoreWebView2CompositionController" => cannot,
        "CreateCoreWebView2CompositionControllerWithOptions" => cannot,
        "CreateWebResourceResponse" => response,
        "get_BrowserVersionString" => version,
        "get_UserDataFolder" => folder,
    }
    OPTIONS: () = CONTROLLER_OPTIONS {}
    CONTROLLER: Controller = CONTROLLER {
        "get_IsVisible" => is_visible,
        "put_IsVisible" => set_visible,
        "get_Bounds" => bounds,
        "put_Bounds" => set_bounds,
        "get_ZoomFactor" => zoom,
        "put_ZoomFactor" => set_zoom,
        "SetBoundsAndZoomFactor" => set_both,
        "MoveFocus" => fine,
        "get_ParentWindow" => parent,
        "put_ParentWindow" => set_parent,
        "NotifyParentWindowPositionChanged" => moved,
        "Close" => close,
        "get_CoreWebView2" => view_of,
        "get_RasterizationScale" => raster,
    }
    VIEW: Mine = VIEW {
        "get_Settings" => settings,
        "get_Source" => source,
        "Navigate" => navigate,
        "NavigateToString" => navigate_to_text,
        "Reload" => reload,
        "Stop" => fine,
        "get_BrowserProcessId" => zero,
        "get_CanGoBack" => zero,
        "get_CanGoForward" => zero,
        "get_ContainsFullScreenElement" => zero,
        "get_DocumentTitle" => title,
        "GoBack" => fine,
        "GoForward" => fine,
        "OpenDevToolsWindow" => fine,
        "AddScriptToExecuteOnDocumentCreated" => add_script,
        "RemoveScriptToExecuteOnDocumentCreated" => remove_script,
        "ExecuteScript" => execute,
        "PostWebMessageAsJson" => post_json,
        "PostWebMessageAsString" => post_text,
        "AddWebResourceRequestedFilter" => add_filter,
        "RemoveWebResourceRequestedFilter" => remove_filter,
        "AddWebResourceRequestedFilterWithRequestSourceKinds" => add_filter,
        "RemoveWebResourceRequestedFilterWithRequestSourceKinds" => remove_filter,
        "SetVirtualHostNameToFolderMapping" => add_host,
        "ClearVirtualHostNameToFolderMapping" => remove_host,
        "get_Environment" => cannot_say,
        "add_NavigationStarting" => add_starting,
        "remove_NavigationStarting" => remove,
        "add_ContentLoading" => add_loading,
        "remove_ContentLoading" => remove,
        "add_NavigationCompleted" => add_completed,
        "remove_NavigationCompleted" => remove,
        "add_DOMContentLoaded" => add_ready,
        "remove_DOMContentLoaded" => remove,
        "add_WebMessageReceived" => add_message,
        "remove_WebMessageReceived" => remove,
        "add_WebResourceRequested" => add_asks,
        "remove_WebResourceRequested" => remove,
    }
    SETTINGS: Arc<View> = SETTINGS {
        "get_IsScriptEnabled" => one,
        "get_IsWebMessageEnabled" => one,
        "get_AreDefaultScriptDialogsEnabled" => one,
        "get_IsStatusBarEnabled" => zero,
        "get_AreDevToolsEnabled" => zero,
        "get_AreDefaultContextMenusEnabled" => one,
        "get_AreHostObjectsAllowed" => zero,
        "get_IsZoomControlEnabled" => zero,
        "get_IsBuiltInErrorPageEnabled" => zero,
        "get_UserAgent" => agent,
        "put_UserAgent" => set_agent,
        "get_AreBrowserAcceleratorKeysEnabled" => zero,
        "get_IsPasswordAutosaveEnabled" => zero,
        "get_IsGeneralAutofillEnabled" => zero,
        "get_IsPinchZoomEnabled" => zero,
        "get_IsSwipeNavigationEnabled" => zero,
    }
    STARTING: Starting = NAVIGATION_STARTING_EVENT_ARGS {
        "get_Uri" => starting_uri,
        "get_IsUserInitiated" => zero,
        "get_IsRedirected" => zero,
        "get_Cancel" => refused,
        "put_Cancel" => refuse,
        "get_NavigationId" => long_one,
    }
    LOADING: () = CONTENT_LOADING_EVENT_ARGS {
        "get_IsErrorPage" => zero,
        "get_NavigationId" => long_one,
    }
    READY: () = DOMCONTENT_LOADED_EVENT_ARGS { "get_NavigationId" => long_one }
    COMPLETED: () = NAVIGATION_COMPLETED_EVENT_ARGS {
        "get_IsSuccess" => one,
        "get_WebErrorStatus" => zero,
        "get_NavigationId" => long_one,
    }
    MESSAGE: Message = WEB_MESSAGE_RECEIVED_EVENT_ARGS {
        "get_Source" => message_from,
        "get_WebMessageAsJson" => message_json,
        "TryGetWebMessageAsString" => message_text,
    }
    ASKS: Asks = WEB_RESOURCE_REQUESTED_EVENT_ARGS {
        "get_Request" => asks_request,
        "get_Response" => asks_response,
        "put_Response" => asks_answer,
        "GetDeferral" => asks_later,
        "get_ResourceContext" => asks_what,
    }
    ASKED: Asked = WEB_RESOURCE_REQUEST {
        "get_Uri" => asked_uri,
        "get_Method" => asked_method,
        "get_Content" => asked_body,
        "get_Headers" => asked_headers,
    }
    ASKED_HEADERS: Headers = HTTP_REQUEST_HEADERS {
        "GetHeader" => header,
        "GetHeaders" => header_walk_of,
        "Contains" => has_header,
        "SetHeader" => set_header,
        "RemoveHeader" => remove_header,
        "GetIterator" => header_walk,
    }
    REPLY: Reply = WEB_RESOURCE_RESPONSE {
        "get_Content" => reply_body,
        "put_Content" => set_reply_body,
        "get_Headers" => reply_headers,
        "get_StatusCode" => reply_status,
        "put_StatusCode" => set_reply_status,
        "get_ReasonPhrase" => reply_why,
        "put_ReasonPhrase" => set_reply_why,
    }
    REPLY_HEADERS: Headers = HTTP_RESPONSE_HEADERS {
        "AppendHeader" => append_header,
        "Contains" => has_header,
        "GetHeader" => header,
        "GetHeaders" => header_walk_of,
        "GetIterator" => header_walk,
    }
    WALK: Walk = HTTP_HEADERS_COLLECTION_ITERATOR {
        "GetCurrentHeader" => walk_now,
        "get_HasCurrentHeader" => walk_has,
        "MoveNext" => walk_next,
    }
    DEFERRAL: Deferral = DEFERRAL { "Complete" => complete }
}

// ── Methods. SAFETY for all: `this` is an object of the kind that has them above, and the other
// arguments are what Microsoft's documentation says. ──

unsafe extern "system" fn fine(_: Raw) -> Answer {
    OK
}

unsafe extern "system" fn zero(_: Raw, out: Out<i32>) -> Answer {
    unsafe { put(out, 0) }
}

unsafe extern "system" fn one(_: Raw, out: Out<i32>) -> Answer {
    unsafe { put(out, 1) }
}

unsafe extern "system" fn long_one(_: Raw, out: Out<u64>) -> Answer {
    unsafe { put(out, 1) }
}

unsafe extern "system" fn cannot_say(_: Raw, out: Out<Raw>) -> Answer {
    unsafe { put(out, null_mut()) };
    NOT_IMPLEMENTED
}

/// It wants to draw the page by itself, into a picture.
unsafe extern "system" fn cannot(_: Raw) -> Answer {
    CANNOT.store(true, Ordering::Relaxed);
    announce();
    NOT_IMPLEMENTED
}

// Environment

unsafe extern "system" fn version(_: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, VERSION) }
}

unsafe extern "system" fn folder(this: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, &data::<Environment>(this).folder) }
}

unsafe extern "system" fn options(_: Raw, out: Out<Raw>) -> Answer {
    unsafe { put(out, make(&OPTIONS, ()).give()) }
}

unsafe extern "system" fn controller_with(
    this: Raw,
    window: Window,
    _: Raw,
    handler: Raw,
) -> Answer {
    unsafe { controller(this, window, handler) }
}

unsafe extern "system" fn controller(_: Raw, window: Window, handler: Raw) -> Answer {
    let Some(handler) = (unsafe { Com::of(handler) }) else {
        return POINTER;
    };
    let Some(view) = View::new(window) else {
        return NOT_IMPLEMENTED;
    };
    let web = make(&VIEW, Mine(view.clone()));
    lock(&view.ui).me = web.raw() as usize;
    let web = RefCell::new(Some(web));
    let own = make(
        &CONTROLLER,
        Controller {
            view: view.clone(),
            web,
        },
    );
    view.door.later(move || {
        // SAFETY: a handler for a new controller
        unsafe { handler.invoke(null_mut(), own.raw()) };
    });
    OK
}

unsafe extern "system" fn response(
    _: Raw,
    body: Raw,
    status: i32,
    why: Text,
    headers: Text,
    out: Out<Raw>,
) -> Answer {
    unsafe {
        let headers = http::headers(&win::text(headers));
        let reply = Reply {
            body: RefCell::new(Com::of(body)),
            status: Cell::new(status),
            why: RefCell::new(win::text(why)),
            headers: make(&REPLY_HEADERS, RefCell::new(headers)),
        };
        put(out, make(&REPLY, reply).give())
    }
}

// Controller

unsafe fn of_controller<'a>(this: Raw) -> &'a Arc<View> {
    &unsafe { data::<Controller>(this) }.view
}

/// Changes something of the window.
unsafe fn change(this: Raw, f: impl FnOnce(&mut Ui)) -> Answer {
    f(&mut lock(&unsafe { of_controller(this) }.ui));
    announce();
    OK
}

unsafe extern "system" fn is_visible(this: Raw, out: Out<i32>) -> Answer {
    unsafe { put(out, lock(&of_controller(this).ui).visible.into()) }
}

unsafe extern "system" fn set_visible(this: Raw, yes: i32) -> Answer {
    unsafe { change(this, |ui| ui.visible = yes != 0) }
}

unsafe extern "system" fn bounds(this: Raw, out: Out<Rect>) -> Answer {
    unsafe { put(out, lock(&of_controller(this).ui).bounds) }
}

/// A Rect is 16 bytes: Windows gives its address.
unsafe extern "system" fn set_bounds(this: Raw, to: *const Rect) -> Answer {
    unsafe { change(this, |ui| ui.bounds = *to) }
}

unsafe extern "system" fn zoom(this: Raw, out: Out<f64>) -> Answer {
    unsafe { put(out, lock(&of_controller(this).ui).zoom) }
}

fn good_zoom(zoom: f64) -> f64 {
    match zoom.is_finite() {
        true => zoom.clamp(0.25, 5.0),
        false => 1.0,
    }
}

unsafe extern "system" fn set_zoom(this: Raw, to: f64) -> Answer {
    unsafe { change(this, |ui| ui.zoom = good_zoom(to)) }
}

unsafe extern "system" fn set_both(this: Raw, to: *const Rect, zoom: f64) -> Answer {
    unsafe { change(this, |ui| (ui.bounds, ui.zoom) = (*to, good_zoom(zoom))) }
}

unsafe extern "system" fn parent(this: Raw, out: Out<Window>) -> Answer {
    unsafe { put(out, lock(&of_controller(this).ui).parent) }
}

unsafe extern "system" fn set_parent(this: Raw, to: Window) -> Answer {
    unsafe { change(this, |ui| ui.parent = to) }
}

unsafe extern "system" fn moved(_: Raw) -> Answer {
    announce();
    OK
}

unsafe extern "system" fn raster(this: Raw, out: Out<f64>) -> Answer {
    unsafe { put(out, win::scale(lock(&of_controller(this).ui).parent)) }
}

unsafe extern "system" fn view_of(this: Raw, out: Out<Raw>) -> Answer {
    let web = unsafe { data::<Controller>(this) }.web.borrow().clone();
    unsafe { put(out, web.map_or(null_mut(), Com::give)) }
}

unsafe extern "system" fn close(this: Raw) -> Answer {
    let controller = unsafe { data::<Controller>(this) };
    controller.view.close();
    let web = controller.web.take();
    drop(web); // may be the last count
    OK
}

// View

unsafe fn of_view<'a>(this: Raw) -> &'a Arc<View> {
    &unsafe { data::<Mine>(this) }.0
}

unsafe extern "system" fn settings(this: Raw, out: Out<Raw>) -> Answer {
    unsafe { put(out, make(&SETTINGS, of_view(this).clone()).give()) }
}

unsafe extern "system" fn agent(this: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, &lock(&data::<Arc<View>>(this).ui).agent) }
}

unsafe extern "system" fn set_agent(this: Raw, to: Text) -> Answer {
    unsafe { lock(&data::<Arc<View>>(this).ui).agent = win::text(to) };
    OK
}

unsafe extern "system" fn source(this: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, &lock(&of_view(this).net).source) }
}

unsafe extern "system" fn title(_: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, "") }
}

unsafe extern "system" fn navigate(this: Raw, to: Text) -> Answer {
    let (view, to) = unsafe { (of_view(this), win::text(to)) };
    match to.as_str() {
        "" => return INVALID,
        "about:blank" => view.go(to, Some(String::new())),
        _ => view.go(to, None),
    }
    OK
}

unsafe extern "system" fn navigate_to_text(this: Raw, html: Text) -> Answer {
    let (view, html) = unsafe { (of_view(this), win::text(html)) };
    view.go("about:blank".into(), Some(html));
    OK
}

unsafe extern "system" fn reload(this: Raw) -> Answer {
    let view = unsafe { of_view(this) };
    let (source, html) = {
        let net = lock(&view.net);
        (net.source.clone(), net.html.clone())
    };
    view.go(source, html);
    OK
}

unsafe extern "system" fn add_script(this: Raw, script: Text, handler: Raw) -> Answer {
    let (view, script, handler) = unsafe { (of_view(this), win::text(script), Com::of(handler)) };
    let id = {
        let mut net = lock(&view.net);
        net.next += 1;
        let id = net.next;
        net.first.push((id, script));
        id
    };
    if let Some(handler) = handler {
        view.door.later(move || {
            // SAFETY: a handler for a number and a text
            win::with_text(&id.to_string(), |id| unsafe {
                handler.invoke(null_mut(), id as Raw)
            });
        });
    }
    OK
}

unsafe extern "system" fn remove_script(this: Raw, id: Text) -> Answer {
    let (view, id) = unsafe { (of_view(this), win::text(id)) };
    lock(&view.net).first.retain(|(n, _)| n.to_string() != id);
    OK
}

unsafe extern "system" fn execute(this: Raw, script: Text, handler: Raw) -> Answer {
    let (view, script, handler) = unsafe { (of_view(this), win::text(script), Com::of(handler)) };
    let id = handler.map_or(0, |handler| {
        let id = {
            let mut net = lock(&view.net);
            net.next += 1;
            net.next as u64
        };
        lock(&view.ui).results.insert(id, handler);
        id
    });
    view.tell(format!(
        "{{\"kind\":\"run\",\"id\":{id},\"text\":{}}}",
        quoted(&script)
    ));
    OK
}

unsafe extern "system" fn post_json(this: Raw, json: Text) -> Answer {
    let (view, json) = unsafe { (of_view(this), win::text(json)) };
    // a line of its own in the events. In JSON these two are only between parts
    let json = json.replace(['\n', '\r'], " ");
    view.tell(format!("{{\"kind\":\"say\",\"data\":{json}}}"));
    OK
}

unsafe extern "system" fn post_text(this: Raw, text: Text) -> Answer {
    let (view, text) = unsafe { (of_view(this), win::text(text)) };
    view.tell(format!("{{\"kind\":\"say\",\"data\":{}}}", quoted(&text)));
    OK
}

unsafe extern "system" fn add_filter(this: Raw, filter: Text) -> Answer {
    let (view, filter) = unsafe { (of_view(this), win::text(filter)) };
    lock(&view.ui).filters.push(filter);
    OK
}

unsafe extern "system" fn remove_filter(this: Raw, filter: Text) -> Answer {
    let (view, filter) = unsafe { (of_view(this), win::text(filter)) };
    let mut ui = lock(&view.ui);
    match ui.filters.iter().position(|f| *f == filter) {
        Some(at) => {
            ui.filters.remove(at);
            OK
        }
        None => NOT_FOUND,
    }
}

unsafe extern "system" fn add_host(this: Raw, host: Text, folder: Text) -> Answer {
    let (view, host, folder) = unsafe { (of_view(this), win::text(host), win::text(folder)) };
    let mut ui = lock(&view.ui);
    ui.hosts.retain(|(h, _)| *h != host);
    ui.hosts.push((host, folder));
    OK
}

unsafe extern "system" fn remove_host(this: Raw, host: Text) -> Answer {
    let (view, host) = unsafe { (of_view(this), win::text(host)) };
    lock(&view.ui).hosts.retain(|(h, _)| *h != host);
    OK
}

macro_rules! events {
    ($($f:ident $event:literal)*) => { $(
        unsafe extern "system" fn $f(this: Raw, handler: Raw, token: Out<i64>) -> Answer {
            let (view, handler) = unsafe { (of_view(this), Com::of(handler)) };
            let Some(handler) = handler else { return POINTER };
            let id = {
                let mut net = lock(&view.net);
                net.next += 1;
                net.next
            };
            lock(&view.ui).handlers.entry($event).or_default().push((id, handler));
            unsafe { put(token, id) };
            OK
        }
    )* };
}

events! {
    add_starting "NavigationStarting"
    add_loading "ContentLoading"
    add_completed "NavigationCompleted"
    add_ready "DOMContentLoaded"
    add_message "WebMessageReceived"
    add_asks "WebResourceRequested"
}

/// The numbers are different for all events of a view.
unsafe extern "system" fn remove(this: Raw, token: i64) -> Answer {
    let view = unsafe { of_view(this) };
    let mut old = Vec::new();
    for all in lock(&view.ui).handlers.values_mut() {
        old.extend(all.extract_if(.., |(id, _)| *id == token));
    }
    drop(old); // may call us
    OK
}

// Arguments of events

unsafe extern "system" fn starting_uri(this: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, &data::<Starting>(this).uri) }
}

unsafe extern "system" fn refused(this: Raw, out: Out<i32>) -> Answer {
    unsafe { put(out, data::<Starting>(this).refused.get().into()) }
}

unsafe extern "system" fn refuse(this: Raw, yes: i32) -> Answer {
    unsafe { data::<Starting>(this) }.refused.set(yes != 0);
    OK
}

unsafe extern "system" fn message_from(this: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, &data::<Message>(this).from) }
}

unsafe extern "system" fn message_json(this: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, &data::<Message>(this).json) }
}

unsafe extern "system" fn message_text(this: Raw, out: Out<*mut u16>) -> Answer {
    match &unsafe { data::<Message>(this) }.text {
        Some(text) => unsafe { win::give(out, text) },
        None => {
            unsafe { put(out, null_mut()) };
            INVALID
        }
    }
}

/// A count on `com` for the plugin.
unsafe fn hand(out: Out<Raw>, com: Option<Com>) -> Answer {
    unsafe { put(out, com.map_or(null_mut(), Com::give)) }
}

unsafe extern "system" fn asks_request(this: Raw, out: Out<Raw>) -> Answer {
    unsafe { hand(out, Some(data::<Asks>(this).request.clone())) }
}

unsafe extern "system" fn asks_response(this: Raw, out: Out<Raw>) -> Answer {
    let answer = unsafe { data::<Asks>(this) }.answer.borrow().clone();
    unsafe { hand(out, answer) }
}

unsafe extern "system" fn asks_answer(this: Raw, answer: Raw) -> Answer {
    let old = unsafe { data::<Asks>(this).answer.replace(Com::of(answer)) };
    drop(old);
    OK
}

unsafe extern "system" fn asks_later(this: Raw, out: Out<Raw>) -> Answer {
    let later = unsafe { data::<Asks>(this) }.later.clone();
    *lock(&later.open) += 1;
    let done = Cell::new(false);
    unsafe { hand(out, Some(make(&DEFERRAL, Deferral { later, done }))) }
}

unsafe extern "system" fn asks_what(this: Raw, out: Out<i32>) -> Answer {
    // DOCUMENT, or OTHER
    unsafe { put(out, if data::<Asks>(this).is_page { 1 } else { 16 }) }
}

unsafe extern "system" fn complete(this: Raw) -> Answer {
    unsafe { data::<Deferral>(this) }.complete();
    OK
}

// Requests and answers

unsafe extern "system" fn asked_uri(this: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, &data::<Asked>(this).uri) }
}

unsafe extern "system" fn asked_method(this: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, &data::<Asked>(this).method) }
}

unsafe extern "system" fn asked_body(this: Raw, out: Out<Raw>) -> Answer {
    let body = unsafe { data::<Asked>(this) }.body.borrow().clone();
    unsafe { hand(out, body) }
}

unsafe extern "system" fn asked_headers(this: Raw, out: Out<Raw>) -> Answer {
    unsafe { hand(out, Some(data::<Asked>(this).headers.clone())) }
}

unsafe extern "system" fn reply_body(this: Raw, out: Out<Raw>) -> Answer {
    let body = unsafe { data::<Reply>(this) }.body.borrow().clone();
    unsafe { hand(out, body) }
}

unsafe extern "system" fn set_reply_body(this: Raw, body: Raw) -> Answer {
    let old = unsafe { data::<Reply>(this).body.replace(Com::of(body)) };
    drop(old);
    OK
}

unsafe extern "system" fn reply_headers(this: Raw, out: Out<Raw>) -> Answer {
    unsafe { hand(out, Some(data::<Reply>(this).headers.clone())) }
}

unsafe extern "system" fn reply_status(this: Raw, out: Out<i32>) -> Answer {
    unsafe { put(out, data::<Reply>(this).status.get()) }
}

unsafe extern "system" fn set_reply_status(this: Raw, to: i32) -> Answer {
    unsafe { data::<Reply>(this) }.status.set(to);
    OK
}

unsafe extern "system" fn reply_why(this: Raw, out: Out<*mut u16>) -> Answer {
    unsafe { win::give(out, &data::<Reply>(this).why.borrow()) }
}

unsafe extern "system" fn set_reply_why(this: Raw, to: Text) -> Answer {
    unsafe { data::<Reply>(this).why.replace(win::text(to)) };
    OK
}

unsafe extern "system" fn header(this: Raw, name: Text, out: Out<*mut u16>) -> Answer {
    let (all, name) = unsafe { (data::<Headers>(this).borrow(), win::text(name)) };
    match http::find(&all, &name) {
        Some(value) => unsafe { win::give(out, value) },
        None => {
            unsafe { put(out, null_mut()) };
            NOT_FOUND
        }
    }
}

unsafe extern "system" fn has_header(this: Raw, name: Text, out: Out<i32>) -> Answer {
    let (all, name) = unsafe { (data::<Headers>(this).borrow(), win::text(name)) };
    unsafe { put(out, http::find(&all, &name).is_some().into()) }
}

unsafe extern "system" fn append_header(this: Raw, name: Text, value: Text) -> Answer {
    let one = unsafe { (win::text(name), win::text(value)) };
    unsafe { data::<Headers>(this) }.borrow_mut().push(one);
    OK
}

unsafe extern "system" fn remove_header(this: Raw, name: Text) -> Answer {
    let name = unsafe { win::text(name) };
    let mut all = unsafe { data::<Headers>(this) }.borrow_mut();
    all.retain(|(n, _)| !n.eq_ignore_ascii_case(&name));
    OK
}

unsafe extern "system" fn set_header(this: Raw, name: Text, value: Text) -> Answer {
    unsafe {
        remove_header(this, name);
        append_header(this, name, value)
    }
}

unsafe extern "system" fn header_walk(this: Raw, out: Out<Raw>) -> Answer {
    let headers = unsafe { data::<Headers>(this) }.borrow().clone();
    unsafe {
        hand(
            out,
            Some(make(
                &WALK,
                Walk {
                    headers,
                    at: Cell::new(0),
                },
            )),
        )
    }
}

unsafe extern "system" fn header_walk_of(this: Raw, name: Text, out: Out<Raw>) -> Answer {
    let name = unsafe { win::text(name) };
    let mut headers = unsafe { data::<Headers>(this) }.borrow().clone();
    headers.retain(|(n, _)| n.eq_ignore_ascii_case(&name));
    unsafe {
        hand(
            out,
            Some(make(
                &WALK,
                Walk {
                    headers,
                    at: Cell::new(0),
                },
            )),
        )
    }
}

unsafe extern "system" fn walk_now(this: Raw, name: Out<*mut u16>, value: Out<*mut u16>) -> Answer {
    let walk = unsafe { data::<Walk>(this) };
    let Some((n, v)) = walk.headers.get(walk.at.get()) else {
        return INVALID;
    };
    unsafe {
        win::give(name, n);
        win::give(value, v)
    }
}

unsafe extern "system" fn walk_has(this: Raw, out: Out<i32>) -> Answer {
    let walk = unsafe { data::<Walk>(this) };
    unsafe { put(out, (walk.at.get() < walk.headers.len()).into()) }
}

unsafe extern "system" fn walk_next(this: Raw, out: Out<i32>) -> Answer {
    let walk = unsafe { data::<Walk>(this) };
    walk.at.set(walk.at.get() + 1);
    unsafe { walk_has(this, out) }
}

// ── What Microsoft's loader in the plugin calls ──

/// # Safety
/// Only for that loader.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CreateWebViewEnvironmentWithOptionsInternal(
    _: u8,
    _: i32,
    folder: Text,
    _: *mut c_void,
    handler: Raw,
) -> Answer {
    win::stay();
    let (folder, handler) = unsafe { (win::text(folder), Com::of(handler)) };
    let Some(handler) = handler else {
        return POINTER;
    };
    let environment = make(&ENVIRONMENT, Environment { folder });
    // Inside the call, not later: JUCE takes it from the handler and goes on at once
    unsafe { handler.invoke(null_mut(), environment.raw()) };
    OK
}

/// S_FALSE: we stay.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> Answer {
    1
}
