//! SPDX-License-Identifier: Apache-2.0
//! `wcr web`: the station's own web page, for a phone or laptop on the same
//! LAN as a headless station (a Raspberry Pi gateway, for example).
//!
//! It runs the station as its child (see [`station`]) and reads it over the
//! same loopback HTTP the desktop app uses, so the station itself is
//! unchanged. HTTPS only, behind one password, and only for LAN addresses
//! unless `[web] allow_public` is set.

mod auth;
pub mod chat;
mod health;
pub mod named_cert;
pub mod software;
mod station;
mod tls;

use crate::config::Config;
use crate::error::{Error, Result};
use axum::body::Body;
use axum::extract::{ConnectInfo, Form, Query, State};
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, Sse};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use auth::{hash_password, MIN_PASSWORD};
pub use station::{state_path as station_state_path, Station};

const LOGIN_PAGE: &str = include_str!("assets/login.html");
const GATEWAY_PAGE: &str = include_str!("assets/gateway.html");
const STYLE: &str = include_str!("assets/station.css");
const GATEWAY_JS: &str = include_str!("assets/gateway.js");
const APP_PAGE: &str = include_str!("assets/app.html");
const APP_JS: &str = include_str!("assets/app.js");
const LOOK_JS: &str = include_str!("assets/look.js");
/// The website's wordmark font (web/fonts, SIL OFL 1.1, see NOTICE), served
/// from wcr itself so the page needs no internet and CSP stays 'self' (#254).
const FIRA_MONO: &[u8] = include_bytes!("assets/fira-mono-400.woff2");
/// The website's mark (web/icons/mark-accent.svg) as the tab icon, so the
/// browser's own `/favicon.ico` ask is not a 404 (#257).
const FAVICON: &str = include_str!("assets/favicon.svg");

#[derive(Clone)]
struct Web {
    cfg_path: PathBuf,
    password_hash: String,
    allow_public: bool,
    sessions: Arc<auth::Sessions>,
    station: Arc<Station>,
    /// The station's loopback HTTP (`/status`, `/mail/*`).
    local: String,
    http: reqwest::Client,
    /// modem73's control port, for the waterfall.
    modem_addr: String,
    modem: Arc<tokio::sync::Mutex<Option<crate::modem::control::ControlClient>>>,
    /// The last spectrum row with bins, and when it came: shown again for a
    /// moment when modem73 has no new audio yet (QA #264).
    spectrum_last: Arc<std::sync::Mutex<Option<(Instant, Value)>>>,
    /// The `/api/whoami` answer: no login, nothing private; `wcr webui`
    /// uses it to tell a wcr web page from anything else on port 8443.
    whoami: Value,
    /// The page's certificates; `name` is the station's own name once it
    /// has a trusted certificate for it.
    certs: Arc<tls::Certs>,
    /// Live Chat, as one more IRC client of the station.
    chat: Arc<chat::Chat>,
    /// The Software card: updates and restarts (#280).
    update: Arc<software::Panel>,
}

/// The mDNS service `wcr web` advertises and `wcr webui` looks for.
pub const MDNS_SERVICE: &str = "_wcr-web._tcp.local.";
/// What `/api/whoami` says in `app`, so `wcr webui` knows it found us.
pub const WHOAMI_APP: &str = "wcr-web";

/// Run the page and the station until `stop` resolves, then stop the station
/// (which ends modem73) before returning. With `page_only` (the desktop
/// app's "Web page" option) the app runs the station: only the page runs
/// here, and it leaves Start, Stop, settings and updates to the app.
pub async fn run(
    cfg_path: &Path,
    page_only: bool,
    stop: impl std::future::Future<Output = ()>,
) -> Result<()> {
    keep_big_blocks_out_of_the_heap();
    let cfg = Config::load(cfg_path)?;
    // A gateway run by `wcr web` always shows as a tower on the map
    // (Tobias, #220). The station child gets WCR_ALWAYS_TOWER=1 (see
    // `station`); wcr.toml is left as it is (#225).
    if cfg.mode.is_gateway() && !page_only {
        println!("map: this gateway shows as a tower (always, under wcr web)");
    }
    if cfg.web.password_hash.trim().is_empty() {
        return Err(Error::config(
            "Set a password for the web page first: wcr web password",
        ));
    }
    let (cert, key) = tls::cert_paths(&cfg.web);
    if tls::ensure_self_signed(&cert, &key)? {
        println!("made a self-signed certificate: {}", cert.display());
    }
    let certs = tls::Certs::load(&cert, &key)?;
    let tls_cfg = tls::server_config(certs.clone())?;
    let tcp = tokio::net::TcpListener::bind(&cfg.web.bind)
        .await
        .map_err(|e| Error::config(format!("[web] bind {}: {e}", cfg.web.bind)))?;
    let listener = tls::TlsListener::new(tcp, tls_cfg)?;
    let station = if page_only {
        Station::beside_app(cfg_path.to_path_buf(), &cfg.status.bind)
    } else {
        Station::new(cfg_path.to_path_buf())
    };
    let web = Web {
        cfg_path: cfg_path.to_path_buf(),
        password_hash: cfg.web.password_hash.clone(),
        allow_public: cfg.web.allow_public,
        sessions: Arc::new(auth::Sessions::default()),
        station: station.clone(),
        local: local_base(&cfg.status.bind),
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .no_proxy()
            .build()
            .map_err(|e| Error::Msg(e.to_string()))?,
        modem_addr: modem_control_addr(&cfg.modem.host, cfg.modem.control_port),
        modem: Arc::new(tokio::sync::Mutex::new(None)),
        spectrum_last: Arc::new(std::sync::Mutex::new(None)),
        whoami: json!({
            "app": WHOAMI_APP,
            "callsign": cfg.callsign,
            "host": this_host(),
            "version": crate::update::current_version(),
        }),
        certs: certs.clone(),
        chat: chat::Chat::start(
            loopback_addr(&cfg.irc.bind),
            cfg.callsign.clone(),
            cfg_path.with_file_name("web-chat.json"),
        ),
        update: Arc::new(software::Panel::default()),
    };
    // Kept for as long as the page runs, so `wcr webui` finds it by name.
    let _mdns = advertise(&cfg.callsign, listener_port(&cfg.web.bind));
    println!(
        "web page: https://{}.local:{} (LAN only{})",
        this_host(),
        listener_port(&cfg.web.bind),
        if cfg.web.allow_public {
            "; allow_public is on"
        } else {
            ""
        }
    );
    // A certificate browsers trust, for the name the hub gives this station.
    // Not when [web] names a certificate of its own.
    if cfg.web.cert.trim().is_empty() {
        tokio::spawn(named_cert::keep(cfg_path.to_path_buf(), certs));
    }
    software::restore_sessions(&web);
    if page_only {
        let app = router(web).into_make_service_with_connect_info::<Peer>();
        tokio::select! {
            r = axum::serve(listener, app) => r.map_err(|e| Error::Msg(e.to_string()))?,
            _ = stop => {}
        }
        return Ok(());
    }
    // Settle the last update first: a version that must roll back restarts
    // on the previous one here, before the station keys anything. Only the
    // version that stays writes the run file `wcr restart` waits on.
    let probation = software::on_start(&web);
    software::write_run_file(cfg_path, listener_port(&cfg.web.bind));
    station.resume().await;
    tokio::spawn(station.clone().supervise());
    if probation {
        tokio::spawn(software::watch_probation(web.clone()));
    }
    tokio::spawn(software::check_now_and_then(web.clone()));
    tokio::spawn(software::restart_on_hangup(web.clone()));
    let app = router(web).into_make_service_with_connect_info::<Peer>();
    tokio::select! {
        r = axum::serve(listener, app) => r.map_err(|e| Error::Msg(e.to_string()))?,
        _ = stop => {}
    }
    station.shutdown().await;
    Ok(())
}

/// Each login checks the password with Argon2, which takes a 19 MB block.
/// glibc's default raises its mmap threshold after the first such block is
/// freed, so later ones come from a worker thread's heap and stay in RSS
/// (+19 MB per login on another thread, QA #225). A fixed threshold keeps
/// big blocks in mmap, so they go back to the system when freed.
fn keep_big_blocks_out_of_the_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only sets an allocator tunable; called before any
    // login can allocate an Argon2 block.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1024 * 1024);
    }
}

fn this_host() -> String {
    hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .unwrap_or_else(|| "this-computer".into())
}

/// Announce the page on the LAN by mDNS (`_wcr-web._tcp`), so `wcr webui`
/// on a laptop finds it even where `raspberrypi.local` does not resolve.
/// Best effort: a LAN without multicast still has the address scan.
fn advertise(callsign: &str, port: &str) -> Option<mdns_sd::ServiceDaemon> {
    let port: u16 = port.parse().ok()?;
    let host = this_host();
    let mdns = mdns_sd::ServiceDaemon::new().ok()?;
    let info = mdns_sd::ServiceInfo::new(
        MDNS_SERVICE,
        &host,
        &format!("{host}.local."),
        "",
        port,
        &[("call", callsign)][..],
    )
    .ok()?
    .enable_addr_auto();
    mdns.register(info).ok()?;
    Some(mdns)
}

/// The browser's address, for the LAN check.
#[derive(Clone, Copy, Debug)]
struct Peer(SocketAddr);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, tls::TlsListener>>
    for Peer
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, tls::TlsListener>) -> Self {
        Peer(*stream.remote_addr())
    }
}

fn router(web: Web) -> Router {
    let private = Router::new()
        .route("/", get(|| async { Html(GATEWAY_PAGE) }))
        .route(
            "/gateway.js",
            get(|| async { asset("text/javascript", GATEWAY_JS) }),
        )
        .route("/api/gateway", get(gateway))
        .route("/api/spectrum", get(spectrum))
        .route("/api/health", get(health))
        .route("/api/station/start", post(start))
        .route("/api/station/stop", post(stop))
        .route("/api/station/setting", post(setting))
        .route("/api/update", get(software::get))
        .route("/api/update/check", post(software::check))
        .route("/api/update/apply", post(software::apply))
        .route("/api/update/restart", post(software::restart_now))
        .route("/app", get(|| async { Html(APP_PAGE) }))
        .route(
            "/app.js",
            get(|| async { asset("text/javascript", APP_JS) }),
        )
        .route("/api/events", get(events))
        .route("/api/chat/send", post(chat_send))
        .route("/api/chat/join", post(chat_join))
        .route("/api/chat/remove", post(chat_remove))
        .route("/api/chat/file", post(chat_file))
        .route("/api/chat/filecancel", post(chat_file_cancel))
        .route("/api/chat/received", get(chat_received))
        .route("/api/stations", get(stations))
        .route("/api/traffic", get(traffic))
        .route("/api/mail", get(mail_list))
        .route("/api/mail/open", get(mail_open))
        .route("/api/mail/send", post(mail_send))
        .route("/api/mail/retry", post(mail_retry))
        .route("/api/mail/delete", post(mail_delete))
        .route("/api/mail/cancel", post(mail_cancel))
        .route("/api/mail/check", post(mail_check))
        .route("/api/mail/get", post(mail_get))
        .route("/logout", post(logout))
        .layer(middleware::from_fn_with_state(web.clone(), require_login));
    Router::new()
        .route(
            "/login",
            get(|State(web): State<Web>, headers: HeaderMap| async move {
                login_page(&web, &headers, "")
            })
            .post(login),
        )
        .route("/station.css", get(|| async { asset("text/css", STYLE) }))
        .route(
            "/look.js",
            get(|| async { asset("text/javascript", LOOK_JS) }),
        )
        .route(
            "/fonts/fira-mono-400.woff2",
            get(|| async { ([(header::CONTENT_TYPE, "font/woff2")], FIRA_MONO).into_response() }),
        )
        .route("/favicon.svg", get(favicon))
        .route("/favicon.ico", get(favicon))
        .route(
            "/api/whoami",
            get(|State(web): State<Web>| async move { Json(whoami(&web)) }),
        )
        .merge(private)
        .layer(middleware::from_fn_with_state(web.clone(), lan_only))
        .layer(middleware::from_fn(security_headers))
        .with_state(web)
}

/// `/api/whoami`, with the station's trusted name once it has one.
fn whoami(web: &Web) -> Value {
    let mut v = web.whoami.clone();
    if let Some(name) = web.certs.name() {
        v["name"] = json!(name);
    }
    v
}

async fn favicon() -> Response {
    asset("image/svg+xml", FAVICON)
}

fn login_page(web: &Web, headers: &HeaderMap, note: &str) -> Html<String> {
    Html(
        LOGIN_PAGE
            .replace("<!--NOTE-->", note)
            .replace("<!--NAME-->", &trusted_name_hint(web, headers)),
    )
}

/// On the login page, when the browser came by IP or `.local` and the
/// station has its own name with a trusted certificate: a link to it.
fn trusted_name_hint(web: &Web, headers: &HeaderMap) -> String {
    let Some(name) = web.certs.name() else {
        return String::new();
    };
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    let (asked, port) = match host.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || h.starts_with('[') => (h, p),
        _ => (host, "443"),
    };
    if asked.eq_ignore_ascii_case(&name) {
        return String::new();
    }
    let port: u16 = port.parse().unwrap_or(443);
    let url = if port == 443 {
        format!("https://{name}/login")
    } else {
        format!("https://{name}:{port}/login")
    };
    format!(
        "<p class=\"name-hint\">No certificate warning next time: <a href=\"{url}\">{name}</a><br><span class=\"dim\">If it does not open, your router blocks it. Keep using this address.</span></p>"
    )
}

fn asset(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

async fn security_headers(request: Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    let h = response.headers_mut();
    let set = |h: &mut HeaderMap, k: &'static str, v: &'static str| {
        h.insert(k, header::HeaderValue::from_static(v));
    };
    set(h, "strict-transport-security", "max-age=31536000");
    set(h, "x-content-type-options", "nosniff");
    set(h, "x-frame-options", "DENY");
    set(h, "referrer-policy", "no-referrer");
    set(h, "cache-control", "no-store");
    set(h, "content-security-policy", CSP);
    response
}

/// The page's content policy. `img-src` allows `blob:` so the page can load
/// a picture the person picked and shrink it before sending (QA #365).
pub const CSP: &str =
    "default-src 'self'; img-src 'self' blob: data:; frame-ancestors 'none'; form-action 'self'";

async fn lan_only(
    State(web): State<Web>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if web.allow_public || is_lan(peer.0.ip()) {
        return next.run(request).await;
    }
    (
        StatusCode::FORBIDDEN,
        "This station's web page answers only on its local network.",
    )
        .into_response()
}

/// Loopback, private, link-local and unique-local addresses.
pub fn is_lan(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_lan(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

fn session(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(auth::cookie_token)
}

async fn require_login(State(web): State<Web>, request: Request<Body>, next: Next) -> Response {
    let ok = session(request.headers()).is_some_and(|t| web.sessions.check(t));
    if ok {
        return next.run(request).await;
    }
    if request.uri().path().starts_with("/api/") {
        return (StatusCode::UNAUTHORIZED, "log in again").into_response();
    }
    Redirect::to("/login").into_response()
}

#[derive(Deserialize)]
struct LoginForm {
    password: String,
}

async fn login(
    State(web): State<Web>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    let hash = web.password_hash.clone();
    let ok = tokio::task::spawn_blocking(move || auth::password_ok(&form.password, &hash))
        .await
        .unwrap_or(false);
    if !ok {
        // Slows guessing; the page says why it is back.
        tokio::time::sleep(Duration::from_secs(1)).await;
        web.station.note("a login failed");
        return (
            StatusCode::UNAUTHORIZED,
            login_page(&web, &headers, "Wrong password."),
        )
            .into_response();
    }
    let token = web.sessions.open();
    let cookie = format!(
        "{}={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={}",
        auth::COOKIE,
        auth::SESSION_IDLE.as_secs()
    );
    ([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response()
}

async fn logout(State(web): State<Web>, headers: HeaderMap) -> Response {
    if let Some(t) = session(&headers) {
        web.sessions.close(t);
    }
    let gone = format!(
        "{}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0",
        auth::COOKIE
    );
    ([(header::SET_COOKIE, gone)], Redirect::to("/login")).into_response()
}

/// With `--page-only` the desktop app runs the station: the page may look
/// but not start, stop or change it.
fn refuse_if_run_by_app(web: &Web) -> Option<Response> {
    web.station.is_run_by_app().then(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({ "ok": false, "error": station::RUN_BY_APP })),
        )
            .into_response()
    })
}

async fn start(State(web): State<Web>) -> Response {
    if let Some(no) = refuse_if_run_by_app(&web) {
        return no;
    }
    web.station.note("start pressed on the web page");
    web.station.start().await;
    Json(json!({ "ok": true })).into_response()
}

async fn stop(State(web): State<Web>) -> Response {
    if let Some(no) = refuse_if_run_by_app(&web) {
        return no;
    }
    web.station.note("stop pressed on the web page");
    web.station.stop().await;
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct SettingBody {
    what: String,
    value: String,
}

/// Mode or preset from the gateway view's pickers (#226), or the Radio+
/// mail gateway (#274): `auto` or a callsign.
async fn setting(State(web): State<Web>, Json(b): Json<SettingBody>) -> Response {
    if let Some(no) = refuse_if_run_by_app(&web) {
        return no;
    }
    if b.what == "mail_gateway" {
        return set_mail_gateway(&web, &b.value).await;
    }
    if b.what == "gateway_mode" {
        return set_gateway_mode(&web, &b.value);
    }
    if b.what == "file_send" {
        return set_file_send(&web, &b.value);
    }
    if b.what == "duty" {
        return set_duty(&web, &b.value);
    }
    if b.what == "bt_vhf_fast" {
        return set_bt_vhf_fast(&web, &b.value);
    }
    if b.what == "encrypt_default" {
        return set_encrypt_default(&web, &b.value);
    }
    if b.what == "freq" {
        return set_dial(&web, &b.value);
    }
    // The node refuses some presets on this link and only says so in chat;
    // give the page the same answer instead of ok (#235).
    if b.what == "preset" {
        let why = crate::presets::Preset::parse(&b.value).and_then(|p| {
            Config::load(&web.cfg_path)
                .ok()
                .and_then(|c| c.modem.preset_refusal(p))
        });
        if let Some(e) = why {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
        }
    }
    match web.chat.radio_setting(&b.what, &b.value) {
        Ok(()) => {
            web.station
                .note(&format!("{} set to {} on the web page", b.what, b.value));
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

/// Save the mail gateway in wcr.toml and, when the station runs, use it now.
/// A typed callsign is kept when Auto is picked (#274).
async fn set_mail_gateway(web: &Web, value: &str) -> Response {
    let v = value.trim().to_ascii_uppercase();
    let auto = v == "AUTO" || v.is_empty();
    if !auto && !crate::proto::is_plausible_callsign(&v) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("{value} is not a callsign") })),
        )
            .into_response();
    }
    let mut cfg = match Config::load(&web.cfg_path) {
        Ok(c) => c,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    };
    if !auto {
        cfg.mail.gateway = v.clone();
    }
    cfg.mail.auto = Some(auto);
    if let Err(e) = cfg.save(&web.cfg_path) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response();
    }
    let _ = web
        .http
        .post(format!("{}/mail/gateway", web.local))
        .json(&json!({ "gateway": cfg.mail.gateway, "auto": auto }))
        .send()
        .await;
    web.station.note(&format!(
        "mail gateway set to {} on the web page",
        if auto { "Auto" } else { v.as_str() }
    ));
    Json(json!({ "ok": true })).into_response()
}

/// Save the gateway mode (chat and mail, or mail only, #272) in wcr.toml
/// and, when the station runs, use it now. Saved while stopped too, so the
/// next Start picks it up.
fn set_gateway_mode(web: &Web, value: &str) -> Response {
    let bad = |e: String| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
    let mut cfg = match Config::load(&web.cfg_path) {
        Ok(c) => c,
        Err(e) => return bad(e.to_string()),
    };
    if let Err(e) = cfg.gateway.set_mode(value) {
        return bad(e);
    }
    if let Err(e) = cfg.save(&web.cfg_path) {
        return bad(e.to_string());
    }
    let name = cfg.gateway.mode_name();
    // Not an error while stopped: the saved value is used at the next Start.
    let _ = web.chat.radio_setting("gateway_mode", name);
    web.station
        .note(&format!("gateway mode set to {name} on the web page"));
    Json(json!({ "ok": true })).into_response()
}

/// Save how a chat file goes out (QA #365) in wcr.toml and, when the
/// station runs, use it now. Saved while stopped too.
fn set_file_send(web: &Web, value: &str) -> Response {
    let bad = |e: String| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
    let mut cfg = match Config::load(&web.cfg_path) {
        Ok(c) => c,
        Err(e) => return bad(e.to_string()),
    };
    if let Err(e) = cfg.rf.set_file_send(value) {
        return bad(e);
    }
    if let Err(e) = cfg.save(&web.cfg_path) {
        return bad(e.to_string());
    }
    let v = cfg.rf.file_send.clone();
    // Not an error while stopped: the saved value is used at the next Start.
    let _ = web.chat.radio_setting("file_send", &v);
    web.station
        .note(&format!("file send set to {v} on the web page"));
    Json(json!({ "ok": true })).into_response()
}

/// Save the experimental vhf-fast over Bluetooth setting (QA #392) in
/// wcr.toml and, when the station runs, use it now. On a Bluetooth radio
/// the switch moves the preset too: on runs vhf-fast, off goes back to
/// vhf-fm.
fn set_bt_vhf_fast(web: &Web, value: &str) -> Response {
    let bad = |e: String| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
    let on = match crate::config::parse_on_off(value) {
        Ok(on) => on,
        Err(e) => return bad(e),
    };
    let mut cfg = match Config::load(&web.cfg_path) {
        Ok(c) => c,
        Err(e) => return bad(e.to_string()),
    };
    cfg.modem.set_bt_vhf_fast(on);
    cfg.normalize();
    if let Err(e) = cfg.save(&web.cfg_path) {
        return bad(e.to_string());
    }
    // Not an error while stopped: the saved value is used at the next Start.
    let _ = web
        .chat
        .radio_setting("bt_vhf_fast", if on { "on" } else { "off" });
    web.station.note(&format!(
        "experimental vhf-fast over Bluetooth turned {} on the web page",
        if on { "on" } else { "off" }
    ));
    Json(json!({ "ok": true })).into_response()
}

/// Save the encryption default in wcr.toml and, when the station runs, use
/// it now. "on" is sent only after the page showed the licence warning, so
/// it also records the warning as accepted. Saved while stopped too.
fn set_encrypt_default(web: &Web, value: &str) -> Response {
    let bad = |e: String| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
    let on = match crate::config::parse_on_off(value) {
        Ok(on) => on,
        Err(e) => return bad(e),
    };
    let mut cfg = match Config::load(&web.cfg_path) {
        Ok(c) => c,
        Err(e) => return bad(e.to_string()),
    };
    cfg.encryption.default_on = on;
    if on {
        cfg.encryption.warning_accepted = true;
    }
    if let Err(e) = cfg.save(&web.cfg_path) {
        return bad(e.to_string());
    }
    // Not an error while stopped: the saved value is used at the next Start.
    if on {
        let _ = web.chat.radio_setting("encrypt", "accept");
    }
    let _ = web
        .chat
        .radio_setting("encrypt", if on { "default on" } else { "default off" });
    web.station.note(&format!(
        "encryption default turned {} on the web page",
        if on { "on" } else { "off" }
    ));
    Json(json!({ "ok": true })).into_response()
}

/// Save the radio type (QA #365) in wcr.toml and, when the station runs,
/// use it now. Saved while stopped too.
fn set_duty(web: &Web, value: &str) -> Response {
    let bad = |e: String| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
    let mut cfg = match Config::load(&web.cfg_path) {
        Ok(c) => c,
        Err(e) => return bad(e.to_string()),
    };
    if let Err(e) = cfg.rf.set_duty(value) {
        return bad(e);
    }
    if let Err(e) = cfg.save(&web.cfg_path) {
        return bad(e.to_string());
    }
    let v = cfg.rf.duty.clone();
    // Not an error while stopped: the saved value is used at the next Start.
    let _ = web.chat.radio_setting("duty", &v);
    web.station
        .note(&format!("radio type set to {v} on the web page"));
    Json(json!({ "ok": true })).into_response()
}

/// Seconds a dial change waits for a starting station to answer.
const DIAL_RETRIES: u32 = 30;

/// Save the dial frequency in wcr.toml and, when the station runs, use it
/// now, as `/radio freq` does in the desktop app (#334). wcr never retunes
/// the radio: the operator turns the radio's own dial.
fn set_dial(web: &Web, value: &str) -> Response {
    let bad = |e: String| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
    let Some(khz) = crate::band::parse_mhz(value) else {
        return bad(format!(
            "{} is not a frequency. Type MHz, e.g. 144.950",
            value.trim()
        ));
    };
    let mut cfg = match Config::load(&web.cfg_path) {
        Ok(c) => c,
        Err(e) => return bad(e.to_string()),
    };
    cfg.rf.frequency_khz = khz;
    if let Err(e) = cfg.save(&web.cfg_path) {
        return bad(e.to_string());
    }
    // Tell the running station. Just after Start the page's link to it can
    // still be connecting, so keep trying for a while instead of losing the
    // change. Not an error while stopped: the saved value is used at the
    // next Start.
    let mhz = crate::band::fmt_mhz(khz);
    if web.chat.radio_setting("freq", &mhz).is_err() {
        let web = web.clone();
        tokio::spawn(async move {
            for _ in 0..DIAL_RETRIES {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                // Stopped, or a newer dial was saved since: nothing to do.
                let saved = Config::load(&web.cfg_path).map(|c| c.rf.frequency_khz);
                if !web.station.wanted().await || saved.ok() != Some(khz) {
                    return;
                }
                if web.chat.radio_setting("freq", &mhz).is_ok() {
                    return;
                }
            }
        });
    }
    let now = crate::band::describe(khz);
    web.station
        .note(&format!("dial set to {now} on the web page"));
    Json(json!({ "ok": true, "now": now, "warning": crate::band::dial_warning(khz) }))
        .into_response()
}

/// The saved dial, whether CAT reads the radio, and the calling spots for
/// the page's dial picker (#334).
fn dial(cfg: Option<&Config>) -> Value {
    let khz = cfg.map(|c| c.rf.frequency_khz).unwrap_or(0);
    let spots: Vec<Value> = crate::band::calling_freqs_unique()
        .into_iter()
        .map(|c| {
            let note = if c.note.is_empty() {
                String::new()
            } else {
                format!(" {}", c.note)
            };
            json!({
                "mhz": crate::band::fmt_mhz(c.khz),
                "name": format!("{} {} {} {}{note}", c.region, c.band(), crate::band::fmt_mhz(c.khz), c.mode),
            })
        })
        .collect();
    json!({
        "mhz": (khz > 0).then(|| crate::band::fmt_mhz(khz)),
        "cat": cfg.is_some_and(|c| c.rig.enabled),
        "warning": crate::band::dial_warning(khz),
        "spots": spots,
    })
}

/// The modes, and the presets this station's link can use, for the pickers.
fn choices(cfg: Option<&Config>) -> Value {
    use crate::presets::Preset;
    let modes: Vec<Value> = crate::modes::Mode::all()
        .iter()
        .map(|m| json!({ "value": m.as_str(), "name": m.display_name() }))
        .collect();
    let presets: Vec<Value> = match cfg {
        // The radio's own TNC is fixed at 1200 bd: no preset to pick.
        Some(c) if c.modem.uses_tnc() => Vec::new(),
        _ => Preset::all()
            .into_iter()
            .filter(|p| !p.is_radio_tnc())
            .filter(|p| cfg.is_none_or(|c| c.modem.link_allows(*p)))
            .map(|p| {
                // QA #392: vhf-fast on a Bluetooth radio is experimental.
                if p == Preset::VhfFast && cfg.is_some_and(|c| c.modem.is_bt_audio()) {
                    json!({
                        "value": p.as_str(),
                        "name": "vhf-fast (experimental)",
                        "about": crate::btaudio::VHF_FAST_WARNING,
                    })
                } else {
                    json!({ "value": p.as_str(), "about": p.description() })
                }
            })
            .collect(),
    };
    json!({ "modes": modes, "presets": presets })
}

/// Everything the gateway view shows, in one answer.
async fn gateway(State(web): State<Web>) -> Json<Value> {
    let state = web.station.state().await;
    let get = |path: &str| {
        let url = format!("{}{path}", web.local);
        let http = web.http.clone();
        async move {
            let r = http.get(url).send().await.ok()?;
            r.json::<Value>().await.ok()
        }
    };
    let (status, relay, outbox) = if state.running {
        tokio::join!(
            get("/status"),
            get("/mail/list?folder=relay"),
            get("/mail/list?folder=outbox")
        )
    } else {
        (None, None, None)
    };
    let status = status.unwrap_or(Value::Null);
    let pick = |rows: Option<Value>, n: usize| -> Vec<Value> {
        rows.and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .take(n)
            .map(|r| {
                json!({
                    "ts": r["ts"],
                    "from": r["from_addr"],
                    "to": r["to_addr"],
                    "subject": r["subject"],
                    "status": r["status"],
                    "via": r["via"],
                })
            })
            .collect()
    };
    let internet = internet_up(&web.cfg_path).await;
    let cfg = Config::load(&web.cfg_path).ok();
    // The set frequency, for the Start question while the station is down.
    let frequency = cfg
        .as_ref()
        .map(|c| c.rf.frequency_khz)
        .filter(|&k| k > 0)
        .map(crate::band::describe);
    // Setup's mail gateway (#274), from wcr.toml so it shows while stopped.
    let mail_gateway = cfg.as_ref().map(|c| {
        json!({
            "auto": c.mail.auto(),
            "gateway": c.mail.gateway,
            "mode": c.mode.as_str(),
        })
    });
    // The gateway mode (#272), from wcr.toml so it shows while stopped.
    let gateway_mode = cfg.as_ref().map(|c| c.gateway.mode_name());
    // How a chat file goes out (QA #365), from wcr.toml.
    let file_send = cfg.as_ref().map(|c| c.rf.file_send.clone());
    // Radio type for rests between long TX (QA #365), from wcr.toml.
    let duty = cfg.as_ref().map(|c| c.rf.duty.clone());
    // Experimental vhf-fast over Bluetooth (QA #392): only on a Bluetooth
    // audio radio, from wcr.toml so it shows while stopped.
    let bt_vhf_fast = cfg
        .as_ref()
        .filter(|c| c.modem.is_bt_audio())
        .map(|c| json!({ "on": c.modem.experimental_bt_vhf_fast, "warning": crate::btaudio::VHF_FAST_WARNING }));
    // Encryption (2026-12), from wcr.toml so it shows while stopped.
    let encrypt = cfg.as_ref().map(|c| {
        json!({
            "on": c.encryption.default_on,
            "accepted": c.encryption.warning_accepted,
            "warning": crate::sealing::words::WARNING,
        })
    });
    Json(json!({
        "encrypt": encrypt,
        "file_send": file_send,
        "duty": duty,
        "bt_vhf_fast": bt_vhf_fast,
        "frequency": frequency,
        "mail_gateway": mail_gateway,
        "gateway_mode": gateway_mode,
        "dial": dial(cfg.as_ref()),
        "choices": choices(cfg.as_ref()),
        "station": state,
        "run_by_app": web.station.is_run_by_app(),
        "answering": !status.is_null(),
        "internet": internet,
        "status": status,
        "relay_mail": pick(relay, 20),
        "outbox": pick(outbox, 20),
        "errors": web.station.errors(20),
        "log": web.station.log_tail(60),
        "now": chrono::Utc::now().timestamp(),
    }))
}

/// The machine's health for the gateway view (#231).
async fn health(State(web): State<Web>, headers: HeaderMap) -> Json<Value> {
    // The address the browser used, so the page can name that interface.
    let served_ip = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| {
            h.parse::<SocketAddr>()
                .ok()
                .map(|a| a.ip())
                .or_else(|| h.parse().ok())
        });
    let node_pid = web.station.pid().await;
    let data_dir = Config::load(&web.cfg_path)
        .ok()
        .and_then(|c| c.store.path.parent().map(Path::to_path_buf))
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(crate::config::default_data_dir);
    let snap =
        tokio::task::spawn_blocking(move || health::snapshot(&data_dir, served_ip, node_pid))
            .await
            .unwrap_or(Value::Null);
    Json(snap)
}

/// The page's live feed: a snapshot of the chat, then each new or changed
/// line, as Server-Sent Events. It ends when the login does.
async fn events(State(web): State<Web>, headers: HeaderMap) -> Response {
    use futures_util::stream;
    let token = session(&headers).unwrap_or_default().to_string();
    let rx = web.chat.subscribe();
    let first = Some(web.chat.snapshot());
    let feed = stream::unfold(
        (rx, first, web, token),
        |(mut rx, first, web, token)| async move {
            if let Some(hello) = first {
                let ev = Event::default().data(hello.to_string());
                return Some((
                    Ok::<_, std::convert::Infallible>(ev),
                    (rx, None, web, token),
                ));
            }
            if !web.sessions.alive(&token) {
                return None;
            }
            let ev = match tokio::time::timeout(KEEP_ALIVE, rx.recv()).await {
                Ok(Ok(v)) => Event::default().data(v.to_string()),
                // Too far behind: start the page over.
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                    Event::default().data(web.chat.snapshot().to_string())
                }
                Ok(Err(_)) => return None,
                // A data event, not a comment, so the page can tell a
                // live stream from one a phone dropped silently.
                Err(_) => Event::default().data(r#"{"type":"ping"}"#),
            };
            Some((Ok(ev), (rx, None, web, token)))
        },
    );
    Sse::new(feed).into_response()
}

/// How often a quiet event stream says it is still there.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

#[derive(Deserialize)]
struct SendBody {
    to: String,
    text: String,
}

async fn chat_send(State(web): State<Web>, Json(b): Json<SendBody>) -> Response {
    match web.chat.send(&b.to, &b.text) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct FileBody {
    to: String,
    name: String,
    /// The file, base64.
    data: String,
}

#[derive(Deserialize)]
struct ReceivedQuery {
    path: String,
}

/// Download a file this station received (the "saved to" link on the page).
/// Only files inside the received-files folder are served, always as a
/// download so a received page or script never runs in the browser.
async fn chat_received(State(web): State<Web>, Query(q): Query<ReceivedQuery>) -> Response {
    let store = Config::load(&web.cfg_path)
        .map(|c| c.store)
        .unwrap_or_else(|_| crate::config::StoreConfig {
            path: crate::config::default_data_dir().join("wcr.db"),
            ..Default::default()
        });
    match received_file(
        &crate::proto::file::received_dir(&store),
        Path::new(&q.path),
    ) {
        Some((name, data)) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{}\"", name.replace('"', "")),
                ),
            ],
            data,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "no such received file").into_response(),
    }
}

/// The file at `path` when it sits inside `dir`: its name and bytes.
fn received_file(dir: &Path, path: &Path) -> Option<(String, Vec<u8>)> {
    let dir = dir.canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    if !path.starts_with(&dir) || !path.is_file() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().to_string();
    Some((name, std::fs::read(&path).ok()?))
}

/// A small file from the page for a direct chat (4 KB, a picture 8 KB; VHF/UHF only).
async fn chat_file(State(web): State<Web>, Json(b): Json<FileBody>) -> Response {
    use base64::Engine as _;
    let Ok(data) = base64::engine::general_purpose::STANDARD.decode(b.data.trim()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "the upload was not readable" })),
        )
            .into_response();
    };
    let store = Config::load(&web.cfg_path)
        .map(|c| c.store.path)
        .unwrap_or_else(|_| crate::config::default_data_dir().join("wcr.db"));
    let dir = crate::proto::file::data_files_dir(&store);
    match web.chat.send_file(&b.to, &b.name, &data, &dir) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct FileCancelBody {
    msgid: String,
}

/// Stop a file we are sending (the Cancel on its line, QA #365 rc13).
async fn chat_file_cancel(State(web): State<Web>, Json(b): Json<FileCancelBody>) -> Response {
    match web.chat.cancel_file(&b.msgid) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct JoinBody {
    channel: String,
}

async fn chat_join(State(web): State<Web>, Json(b): Json<JoinBody>) -> Response {
    match web.chat.join(&b.channel) {
        Ok(ch) => Json(json!({ "ok": true, "channel": ch })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct RemoveBody {
    conv: String,
}

/// Leave a group or delete a direct chat (see [`chat::Chat::remove`]).
async fn chat_remove(State(web): State<Web>, Json(b): Json<RemoveBody>) -> Response {
    match web.chat.remove(&b.conv) {
        Ok(id) => Json(json!({ "ok": true, "conv": id })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

/// Stations heard, newest first, from the station's own status.
async fn stations(State(web): State<Web>) -> Json<Value> {
    let status = web
        .local_get("/status")
        .await
        .ok()
        .and_then(|(_, v)| serde_json::from_str::<Value>(&v).ok())
        .unwrap_or(Value::Null);
    let mut heard = status["heard"].as_array().cloned().unwrap_or_default();
    heard.sort_by_key(|h| std::cmp::Reverse(h["last_heard"].as_u64().unwrap_or(0)));
    Json(json!({
        "me": status["callsign"],
        "mode": status["mode"],
        "preset": status["preset"],
        "heard": heard,
        "encrypt": {
            "accepted": status["encrypt_accepted"],
            "default": status["encrypt_default"],
            "chats": status["encrypt_chats"],
            "swaps": status["encrypt_swaps"],
        },
        "now": chrono::Utc::now().timestamp(),
    }))
}

#[derive(Deserialize)]
struct TrafficQ {
    #[serde(default)]
    since: u64,
}

/// The all-traffic monitor (#243): frames heard or sent since `since`.
/// A stopped station has no traffic: an empty list, not a 503, so the
/// stopped page logs no console errors (#257).
async fn traffic(State(web): State<Web>, Query(q): Query<TrafficQ>) -> Response {
    match web.local_get(&format!("/traffic?since={}", q.since)).await {
        Ok((code, body)) => json_response(code, body),
        Err(_) => Json(stopped_traffic(q.since)).into_response(),
    }
}

fn stopped_traffic(since: u64) -> Value {
    json!({ "rows": [], "last": since, "stopped": true })
}

#[derive(Deserialize)]
struct FolderQ {
    folder: String,
}

/// The station's mail folders, for the Mail tab. Only the folders the page
/// shows are passed on.
async fn mail_list(State(web): State<Web>, Query(q): Query<FolderQ>) -> Response {
    if !matches!(q.folder.as_str(), "inbox" | "outbox" | "sent") {
        return (StatusCode::BAD_REQUEST, "unknown folder").into_response();
    }
    let path = format!("/mail/list?folder={}", q.folder);
    let (code, body) = match web.local_get(&path).await {
        Ok(r) => r,
        Err(r) => return r,
    };
    let mut out = json!({ "rows": serde_json::from_str::<Value>(&body).unwrap_or(Value::Null) });
    // Radio+ headers waiting at the gateway sit at the top of the inbox.
    if q.folder == "inbox" && code.is_success() {
        if let Ok((_, waiting)) = web.local_get("/mail/waiting").await {
            out["waiting"] = serde_json::from_str::<Value>(&waiting).unwrap_or(Value::Null);
        }
    }
    // Why mail cannot go, and the Radio+ gateway in use (#274, #275).
    if let Ok((_, tab)) = web.local_get("/mail/tab").await {
        let tab = serde_json::from_str::<Value>(&tab).unwrap_or(Value::Null);
        out["block"] = tab["block"].clone();
        out["gateway_line"] = tab["gateway_line"].clone();
        // Radio+ Get progress and the last mail in, for the bars and the
        // "new mail" line that opens it.
        out["get"] = tab["get"].clone();
        out["newest"] = tab["newest"].clone();
        out["unread"] = tab["unread"].clone();
        // What can be attached here, and the mail this gateway is receiving
        // over the radio (QA #365 rc13: neither reached the page, so the
        // form stayed on its built-in 8 KB).
        out["attach"] = tab["attach"].clone();
        out["receiving"] = tab["receiving"].clone();
    }
    json_response(code, out.to_string())
}

#[derive(Deserialize)]
struct IdQ {
    id: String,
}

async fn mail_open(State(web): State<Web>, Query(q): Query<IdQ>) -> Response {
    let path = format!(
        "/mail/open?id={}",
        url::form_urlencoded::byte_serialize(q.id.as_bytes()).collect::<String>()
    );
    match web.local_get(&path).await {
        Ok((code, body)) => json_response(code, body),
        Err(r) => r,
    }
}

async fn mail_send(State(web): State<Web>, Json(b): Json<Value>) -> Response {
    let body = json!({
        "to": b["to"],
        "subject": b["subject"],
        "body": b["body"],
        "files": b["files"],
        "sealed": b["sealed"],
    });
    web.local_post("/mail/compose", body).await
}

async fn mail_retry(State(web): State<Web>, Json(b): Json<Value>) -> Response {
    web.local_post("/mail/retry", json!({ "id": b["id"] }))
        .await
}

/// Delete a mail from the station's store (the Pi page had no delete).
async fn mail_delete(State(web): State<Web>, Json(b): Json<Value>) -> Response {
    web.local_post("/mail/delete", json!({ "id": b["id"] }))
        .await
}

async fn mail_cancel(State(web): State<Web>, Json(b): Json<Value>) -> Response {
    web.local_post("/mail/cancel", json!({ "id": b["id"] }))
        .await
}

async fn mail_check(State(web): State<Web>) -> Response {
    web.local_post("/mail/check", json!({})).await
}

async fn mail_get(State(web): State<Web>, Json(b): Json<Value>) -> Response {
    web.local_post("/mail/get", b).await
}

fn json_response(code: reqwest::StatusCode, body: String) -> Response {
    let code = StatusCode::from_u16(code.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    (code, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

fn station_down() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": "the station is not running" })),
    )
        .into_response()
}

impl Web {
    /// GET on the station's loopback HTTP: status and body, or a reply
    /// saying the station is down.
    async fn local_get(
        &self,
        path: &str,
    ) -> std::result::Result<(reqwest::StatusCode, String), Response> {
        let r = self
            .http
            .get(format!("{}{path}", self.local))
            .send()
            .await
            .map_err(|_| station_down())?;
        let code = r.status();
        Ok((code, r.text().await.unwrap_or_default()))
    }

    /// POST to the station's loopback mail API, with its answer passed on
    /// (an error is plain text there; it goes to the page as `error`).
    async fn local_post(&self, path: &str, body: Value) -> Response {
        let Ok(r) = self
            .http
            .post(format!("{}{path}", self.local))
            .json(&body)
            .send()
            .await
        else {
            return station_down();
        };
        let code = r.status();
        let text = r.text().await.unwrap_or_default();
        if code.is_success() {
            json_response(code, text)
        } else {
            let why = if text.trim().is_empty() {
                code.canonical_reason().unwrap_or("failed").to_string()
            } else {
                text
            };
            json_response(code, json!({ "error": why }).to_string())
        }
    }
}

/// A loopback listener's address as seen from this computer.
fn loopback_addr(bind: &str) -> String {
    format!("127.0.0.1:{}", listener_port(bind))
}

/// modem73's control port as seen from this computer: `0.0.0.0` (opened
/// to the network on purpose) is reached on loopback.
fn modem_control_addr(host: &str, port: u16) -> String {
    let host = match host.trim() {
        "" | "0.0.0.0" => "127.0.0.1",
        h => h,
    };
    format!("{host}:{port}")
}

/// One row of the waterfall: modem73's audio spectrum, read over its
/// loopback control port and passed on behind the page's password. The
/// page asks only while it is open and visible, and modem73 stops keeping
/// audio for it a few seconds after the last ask.
///
/// `bins` is dB below full scale from 0 Hz up, `hz_per_bin` apart; empty
/// with a `why` when there is nothing to show (`stopped`, `no modem`,
/// `old modem`, or `no audio` when no new audio came in for longer than
/// [`SPECTRUM_HOLD`], so a stalled capture is not shown as live for long).
/// A short gap (audio comes in chunks, or another client asked just before)
/// answers the last good row again with `held: true` (QA #264).
async fn spectrum(State(web): State<Web>) -> Json<Value> {
    let empty = |why: &str| Json(json!({ "bins": [], "why": why }));
    if !web.station.state().await.running {
        return empty("stopped");
    }
    let mut slot = web.modem.lock().await;
    if slot.is_none() {
        // Bounded like the ask below: a connect that hangs would hold the
        // page's spectrum requests, and the page, until a reload (#271).
        let connect = crate::modem::control::ControlClient::connect(&web.modem_addr);
        match tokio::time::timeout(Duration::from_secs(2), connect).await {
            // Frame events are not needed here; dropping their receiver is fine.
            Ok(Ok((client, _events))) => *slot = Some(client),
            _ => return empty("no modem"),
        }
    }
    let Some(client) = slot.as_ref() else {
        return empty("no modem");
    };
    let ask = client.request(json!({ "cmd": "get_spectrum" }));
    match tokio::time::timeout(Duration::from_secs(1), ask).await {
        Ok(Ok(v)) if v["no_audio"] == json!(true) || v["bins"].is_array() => {
            let mut last = web.spectrum_last.lock().unwrap_or_else(|e| e.into_inner());
            Json(spectrum_row(&v, &mut last, Instant::now()))
        }
        // A modem73 without the wcr patch answers "unknown command".
        Ok(Ok(_)) => empty("old modem"),
        _ => {
            *slot = None;
            empty("no modem")
        }
    }
}

/// How long the last good spectrum row stands in for "no audio". The page
/// asks every 250 ms; a capture that stays quiet longer than this is
/// reported as `no audio`.
const SPECTRUM_HOLD: Duration = Duration::from_secs(2);

/// The page's answer for one modem73 `get_spectrum` reply `v`. A row with
/// bins is remembered in `last`; a `no_audio` reply while receiving gets
/// that row back (`held: true`) if it is younger than [`SPECTRUM_HOLD`].
fn spectrum_row(v: &Value, last: &mut Option<(Instant, Value)>, now: Instant) -> Value {
    if v["no_audio"] != json!(true) {
        let row = json!({
            "bins": v["bins"],
            "hz_per_bin": v["hz_per_bin"],
            "tx": v["tx"],
        });
        if v["bins"].as_array().is_some_and(|b| !b.is_empty()) {
            *last = Some((now, row.clone()));
        }
        return row;
    }
    let receiving = v["tx"] != json!(true);
    match last.as_ref() {
        Some((at, row)) if receiving && now.duration_since(*at) < SPECTRUM_HOLD => {
            let mut row = row.clone();
            row["held"] = json!(true);
            row
        }
        _ => json!({ "bins": [], "why": "no audio", "tx": v["tx"] }),
    }
}

/// Can this computer resolve the hub's name? A cheap stand-in for "the
/// internet is up" that does not wait on the hub itself.
async fn internet_up(cfg_path: &Path) -> bool {
    let Ok(cfg) = Config::load(cfg_path) else {
        return false;
    };
    let Some(host) = url::Url::parse(&cfg.hub.url)
        .ok()
        .and_then(|u| u.host_str().map(|h| format!("{h}:443")))
    else {
        return false;
    };
    tokio::time::timeout(Duration::from_secs(2), tokio::net::lookup_host(host))
        .await
        .is_ok_and(|r| r.is_ok_and(|mut a| a.next().is_some()))
}

fn local_base(bind: &str) -> String {
    let port = listener_port(bind);
    format!("http://127.0.0.1:{port}")
}

fn listener_port(bind: &str) -> &str {
    bind.rsplit(':').next().unwrap_or("8074")
}

/// `wcr web password`: ask twice, save the hash in `[web]`.
pub fn set_password(cfg_path: &Path) -> Result<()> {
    let mut cfg = Config::load(cfg_path)?;
    let password = dialoguer::Password::new()
        .with_prompt(format!(
            "Web page password (at least {MIN_PASSWORD} characters)"
        ))
        .with_confirmation("Again", "The two did not match")
        .interact()
        .map_err(|e| Error::Msg(e.to_string()))?;
    cfg.web.password_hash = hash_password(&password).map_err(Error::Msg)?;
    cfg.save(cfg_path)?;
    println!("saved in {}", cfg_path.display());
    Ok(())
}

/// The systemd unit for a headless station: starts at boot, comes back
/// after a crash, runs as `user` with that user's config.
pub fn systemd_unit(exe: &Path, user: &str, cfg_path: &Path) -> String {
    format!(
        "[Unit]\n\
         Description=WeeChat Radio station and web page\n\
         Wants=network-online.target\n\
         After=network-online.target sound.target\n\n\
         [Service]\n\
         User={user}\n\
         SupplementaryGroups=audio dialout\n\
         ExecStart={} -c {} web\n\
         Restart=always\n\
         RestartSec=5\n\n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        exe.display(),
        cfg_path.display()
    )
}

pub const UNIT_PATH: &str = "/etc/systemd/system/wcr-web.service";

/// `sudo wcr web install`: write and start the system service for the user
/// who ran sudo.
#[cfg(target_os = "linux")]
pub fn install(cfg_path: &Path) -> Result<()> {
    let user = std::env::var("SUDO_USER")
        .ok()
        .filter(|u| !u.is_empty() && u != "root")
        .ok_or_else(|| {
            Error::config("Run it with sudo from your own account: sudo wcr web install")
        })?;
    // sudo gives root's home, so the default config path points into /root.
    let cfg_path = match user_home(&user) {
        Some(home) => under_home(cfg_path, Path::new("/root"), &home),
        None => cfg_path.to_path_buf(),
    };
    if !cfg_path.exists() {
        return Err(Error::config(format!(
            "no config at {}. Run `wcr setup` first (without sudo).",
            cfg_path.display()
        )));
    }
    // Installing the service is the operator asking for the station to run,
    // so the first start puts it on the air. Later restarts follow the
    // page's Start / Stop (#247 B1).
    let state = station::state_path(&cfg_path);
    std::fs::write(&state, format!("{}\n", station::STATE_START))
        .map_err(|e| Error::Msg(format!("{}: {e}", state.display())))?;
    let _ = std::process::Command::new("chown")
        .arg(&user)
        .arg(&state)
        .status();
    let exe = std::env::current_exe()?;
    std::fs::write(UNIT_PATH, systemd_unit(&exe, &user, &cfg_path))
        .map_err(|e| Error::Msg(format!("{UNIT_PATH}: {e} (run it with sudo)")))?;
    for args in [
        &["daemon-reload"][..],
        &["enable", "--now", "wcr-web.service"][..],
    ] {
        let ok = std::process::Command::new("systemctl")
            .args(args)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return Err(Error::Msg(format!("systemctl {} failed", args.join(" "))));
        }
    }
    println!("installed {UNIT_PATH}; it starts at boot and restarts after a crash");
    match link_for_ssh(&exe, Path::new(SSH_LINK)) {
        Ok(Some(note)) => println!("{note}"),
        Ok(None) => {}
        Err(e) => println!("could not link {SSH_LINK}: {e} (ssh commands need the full path)"),
    }
    println!(
        "updates and restarts need no sudo from now on: use the web page's Software card, or wcr update / wcr restart"
    );
    Ok(())
}

/// Where `wcr web install` links wcr, so `ssh pi@host wcr status` finds it:
/// a non-interactive shell never reads ~/.bashrc's PATH (#280).
pub const SSH_LINK: &str = "/usr/local/bin/wcr";

/// Link `link` to `exe` unless it already is, or is a real file (left alone).
pub fn link_for_ssh(exe: &Path, link: &Path) -> std::io::Result<Option<String>> {
    if std::fs::read_link(link).is_ok_and(|t| t == exe) {
        return Ok(None);
    }
    if link.exists() && std::fs::symlink_metadata(link).is_ok_and(|m| !m.file_type().is_symlink()) {
        return Ok(Some(format!(
            "left {} alone (it is not a link to {})",
            link.display(),
            exe.display()
        )));
    }
    let _ = std::fs::remove_file(link);
    #[cfg(unix)]
    std::os::unix::fs::symlink(exe, link)?;
    Ok(Some(format!(
        "linked {} to {} (for ssh commands)",
        link.display(),
        exe.display()
    )))
}

/// `path` moved from `from` to `to` when it lies under `from`.
pub fn under_home(path: &Path, from: &Path, to: &Path) -> PathBuf {
    match path.strip_prefix(from) {
        Ok(rest) => to.join(rest),
        Err(_) => path.to_path_buf(),
    }
}

#[cfg(target_os = "linux")]
fn user_home(user: &str) -> Option<PathBuf> {
    let name = std::ffi::CString::new(user).ok()?;
    // SAFETY: getpwnam returns a pointer into static storage or null; the
    // home directory is copied out before anything else calls it.
    unsafe {
        let pw = libc::getpwnam(name.as_ptr());
        if pw.is_null() || (*pw).pw_dir.is_null() {
            return None;
        }
        let dir = std::ffi::CStr::from_ptr((*pw).pw_dir).to_str().ok()?;
        Some(PathBuf::from(dir))
    }
}

#[cfg(not(target_os = "linux"))]
pub fn install(_cfg_path: &Path) -> Result<()> {
    Err(Error::config(
        "wcr web install is for Linux (Raspberry Pi OS). Elsewhere, run `wcr web` yourself.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// QA #365: the page shrinks a picked picture by loading it from a
    /// `blob:` URL. The served policy must allow that, and still keep
    /// everything else to this station.
    #[tokio::test]
    async fn served_policy_allows_blob_pictures() {
        let app = Router::new()
            .route("/", axum::routing::get(|| async { "ok" }))
            .layer(middleware::from_fn(security_headers));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let resp = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{addr}/"))
            .send()
            .await
            .unwrap();
        let csp = resp.headers()["content-security-policy"].to_str().unwrap();
        let img = csp
            .split(';')
            .map(str::trim)
            .find(|d| d.starts_with("img-src"))
            .expect("img-src");
        assert!(img.split(' ').any(|s| s == "blob:"), "{csp}");
        assert!(csp.starts_with("default-src 'self';"), "{csp}");
        assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    }

    /// The "saved to" download serves received files only.
    #[test]
    fn only_received_files_download() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("WeeChat Radio");
        std::fs::create_dir_all(dir.join("G4ABC")).unwrap();
        std::fs::write(dir.join("G4ABC/map.gpx"), b"gpx").unwrap();
        std::fs::write(tmp.path().join("secret.txt"), b"no").unwrap();
        let got = received_file(&dir, &dir.join("G4ABC/map.gpx")).unwrap();
        assert_eq!(got, ("map.gpx".to_string(), b"gpx".to_vec()));
        assert!(received_file(&dir, &tmp.path().join("secret.txt")).is_none());
        assert!(received_file(&dir, &dir.join("G4ABC/../../secret.txt")).is_none());
        assert!(received_file(&dir, &dir.join("G4ABC")).is_none());
    }

    /// #257: the tab icon is the website's mark, every page names it, and a
    /// stopped station's traffic is an empty list (the page keeps its rows).
    #[test]
    fn favicon_and_stopped_traffic() {
        assert!(FAVICON.starts_with("<svg") && FAVICON.contains("viewBox=\"0 0 64 60\""));
        for page in [LOGIN_PAGE, GATEWAY_PAGE, APP_PAGE] {
            assert!(page.contains(r#"<link rel="icon" type="image/svg+xml" href="/favicon.svg">"#));
        }
        let t = stopped_traffic(42);
        assert_eq!(t["rows"], json!([]));
        assert_eq!(t["last"], 42);
    }

    /// QA #264: 3 of 20 spectrum asks on the Pi answered "no audio" while
    /// receiving. A short gap shows the last good row again; a long one, or
    /// one with nothing to show yet, still says "no audio".
    #[test]
    fn a_short_audio_gap_keeps_the_last_spectrum_row() {
        let t0 = Instant::now();
        let mut last = None;
        let gap = json!({ "no_audio": true, "tx": false });
        let none = spectrum_row(&gap, &mut last, t0);
        assert_eq!(none["why"], "no audio");
        let good = json!({ "bins": [-80.0, -70.0], "hz_per_bin": 31.25, "tx": false });
        let row = spectrum_row(&good, &mut last, t0);
        assert_eq!(row["bins"], json!([-80.0, -70.0]));
        assert!(row.get("held").is_none());
        let held = spectrum_row(&gap, &mut last, t0 + Duration::from_millis(250));
        assert_eq!(held["bins"], json!([-80.0, -70.0]));
        assert_eq!(held["hz_per_bin"], 31.25);
        assert_eq!(held["held"], true);
        assert!(held.get("why").is_none());
        let stale = spectrum_row(&gap, &mut last, t0 + SPECTRUM_HOLD);
        assert_eq!(stale["why"], "no audio");
        assert_eq!(stale["bins"], json!([]));
        // Our own TX is shown as TX, never as an old receive row.
        let tx = json!({ "no_audio": true, "tx": true });
        let keyed = spectrum_row(&tx, &mut last, t0 + Duration::from_millis(500));
        assert_eq!(keyed["tx"], true);
        assert_eq!(keyed["bins"], json!([]));
    }

    #[test]
    fn the_waterfall_reaches_modem73_on_loopback() {
        assert_eq!(modem_control_addr("127.0.0.1", 8073), "127.0.0.1:8073");
        assert_eq!(modem_control_addr("0.0.0.0", 8073), "127.0.0.1:8073");
        assert_eq!(modem_control_addr("", 9000), "127.0.0.1:9000");
        assert_eq!(modem_control_addr("192.168.1.9", 8073), "192.168.1.9:8073");
    }

    #[test]
    fn only_lan_addresses_count_as_lan() {
        for ip in [
            "127.0.0.1",
            "10.0.0.5",
            "172.16.4.1",
            "192.168.1.20",
            "169.254.3.3",
            "::1",
            "fd12::1",
            "fe80::1",
            "::ffff:192.168.1.2",
        ] {
            assert!(is_lan(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "172.32.0.1", "2001:db8::1", "::ffff:1.1.1.1"] {
            assert!(!is_lan(ip.parse().unwrap()), "{ip}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn wcr_is_linked_for_ssh_once_and_a_real_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("wcr");
        std::fs::write(&exe, "bin").unwrap();
        let link = dir.path().join("usr-local-wcr");
        assert!(link_for_ssh(&exe, &link)
            .unwrap()
            .unwrap()
            .starts_with("linked"));
        assert_eq!(std::fs::read_link(&link).unwrap(), exe);
        assert_eq!(link_for_ssh(&exe, &link).unwrap(), None);
        let real = dir.path().join("real-wcr");
        std::fs::write(&real, "other").unwrap();
        assert!(link_for_ssh(&exe, &real)
            .unwrap()
            .unwrap()
            .starts_with("left"));
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "other");
    }

    #[test]
    fn the_unit_restarts_and_starts_at_boot() {
        let unit = systemd_unit(
            Path::new("/usr/local/bin/wcr"),
            "pi",
            Path::new("/home/pi/.config/wcr/wcr.toml"),
        );
        assert!(unit.contains("User=pi\n"));
        assert!(
            unit.contains("ExecStart=/usr/local/bin/wcr -c /home/pi/.config/wcr/wcr.toml web\n")
        );
        assert!(unit.contains("Restart=always\n"));
        assert!(unit.contains("WantedBy=multi-user.target\n"));
    }

    #[test]
    fn sudo_config_paths_move_to_the_users_home() {
        let moved = under_home(
            Path::new("/root/.config/wcr/wcr.toml"),
            Path::new("/root"),
            Path::new("/home/pi"),
        );
        assert_eq!(moved, Path::new("/home/pi/.config/wcr/wcr.toml"));
        let kept = under_home(
            Path::new("/srv/wcr.toml"),
            Path::new("/root"),
            Path::new("/home/pi"),
        );
        assert_eq!(kept, Path::new("/srv/wcr.toml"));
    }

    #[test]
    fn the_station_is_read_on_loopback() {
        assert_eq!(local_base("127.0.0.1:8074"), "http://127.0.0.1:8074");
        assert_eq!(local_base("0.0.0.0:9000"), "http://127.0.0.1:9000");
    }

    /// QA #392: the Pi page offers vhf-fast on a Bluetooth audio radio only
    /// with the experimental setting, and tags it; hf-good never.
    #[test]
    fn bluetooth_picker_offers_vhf_fast_only_on_the_experimental_setting() {
        let mut cfg = Config::default();
        cfg.modem.ptt = "bluetooth".into();
        let names = |c: &Config| -> Vec<String> {
            choices(Some(c))["presets"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["value"].as_str().unwrap().to_string())
                .collect()
        };
        let off = names(&cfg);
        assert!(!off.contains(&"vhf-fast".to_string()), "{off:?}");
        assert!(!off.contains(&"hf-good".to_string()), "{off:?}");
        cfg.modem.experimental_bt_vhf_fast = true;
        let on = names(&cfg);
        assert!(on.contains(&"vhf-fast".to_string()), "{on:?}");
        assert!(!on.contains(&"hf-good".to_string()), "{on:?}");
        let fast = choices(Some(&cfg))["presets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["value"] == "vhf-fast")
            .cloned()
            .unwrap();
        assert_eq!(fast["name"], "vhf-fast (experimental)");
        assert!(fast["about"]
            .as_str()
            .unwrap()
            .contains("untested over Bluetooth"));
        // A cabled radio is unchanged: vhf-fast with no tag.
        cfg.modem.ptt = "digirig".into();
        let fast = choices(Some(&cfg))["presets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["value"] == "vhf-fast")
            .cloned()
            .unwrap();
        assert!(fast.get("name").is_none());
    }
}
