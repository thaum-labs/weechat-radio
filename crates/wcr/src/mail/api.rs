//! SPDX-License-Identifier: Apache-2.0
//! Local HTTP for the desktop Email tab. Mounted beside `/status`.

use super::status::MailView;
use super::store::{CopySettings, WaitHeader};
use super::MailHandle;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

pub type MailSlot = Arc<parking_lot::Mutex<Option<MailHandle>>>;

pub fn router(slot: MailSlot) -> Router {
    use axum::middleware;
    Router::new()
        .route("/mail/tab", get(tab))
        .route("/mail/list", get(list))
        .route("/mail/open", get(open_one))
        .route("/mail/waiting", get(waiting))
        .route("/mail/copy", get(copy_get))
        .route("/mail/compose", post(compose))
        .route("/mail/delete", post(delete_one))
        .route("/mail/retry", post(retry_one))
        .route("/mail/cancel", post(cancel_one))
        .route("/mail/check", post(check))
        .route("/mail/get", post(get_msgs))
        .route("/mail/copy", post(copy_set))
        .route("/mail/copy/confirm", post(copy_confirm))
        .route("/mail/gateway", post(gateway_set))
        .layer(axum::Extension(slot))
        .layer(middleware::from_fn(
            crate::http_local::require_loopback_host,
        ))
}

async fn handle(slot: &MailSlot) -> std::result::Result<MailHandle, StatusCode> {
    slot.lock().clone().ok_or(StatusCode::SERVICE_UNAVAILABLE)
}

async fn tab(axum::Extension(slot): axum::Extension<MailSlot>) -> Result<Json<Value>, StatusCode> {
    let h = handle(&slot).await?;
    Ok(Json(h.tab_json()))
}

#[derive(Deserialize)]
struct FolderQ {
    folder: String,
}

/// Every row carries `status` (chip, bracket mark, word, reason) and `hops`.
async fn list(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Query(q): Query<FolderQ>,
) -> Result<Json<Vec<MailView>>, StatusCode> {
    let h = handle(&slot).await?;
    let rows = h.store.list(&q.folder).map_err(store_err)?;
    Ok(Json(rows.into_iter().map(|r| h.view(r)).collect()))
}

#[derive(Deserialize)]
struct IdQ {
    id: String,
}

async fn open_one(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Query(q): Query<IdQ>,
) -> Result<Json<MailView>, StatusCode> {
    let h = handle(&slot).await?;
    let _ = h.store.mark_read(&q.id);
    match h.store.get(&q.id) {
        Ok(Some(row)) => Ok(Json(h.view(row))),
        Ok(None) => Err(StatusCode::NOT_FOUND),
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn waiting(
    axum::Extension(slot): axum::Extension<MailSlot>,
) -> Result<Json<Vec<WaitHeader>>, StatusCode> {
    let h = handle(&slot).await?;
    h.store.waiting().map(Json).map_err(store_err)
}

async fn copy_get(
    axum::Extension(slot): axum::Extension<MailSlot>,
) -> Result<Json<CopySettings>, StatusCode> {
    let h = handle(&slot).await?;
    let call = h.cfg.lock().callsign.clone();
    h.store.copy(&call).map(Json).map_err(store_err)
}

#[derive(Deserialize)]
struct ComposeBody {
    to: String,
    subject: String,
    body: String,
    /// Attached files, in order: name and base64 bytes (the Pi page).
    #[serde(default)]
    files: Vec<FileBody>,
    /// One attached file, as pages before rc14 send it.
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    file_data: String,
    /// The New mail padlock; absent means the station default.
    #[serde(default)]
    sealed: Option<bool>,
}

#[derive(Deserialize)]
struct FileBody {
    name: String,
    data: String,
}

async fn compose(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Json(b): Json<ComposeBody>,
) -> Result<Json<Value>, (StatusCode, String)> {
    use base64::Engine as _;
    let h = handle(&slot)
        .await
        .map_err(|s| (s, "mail starting".into()))?;
    let mut sent: Vec<(String, String)> = b.files.into_iter().map(|f| (f.name, f.data)).collect();
    if !b.file_data.is_empty() {
        sent.push((b.file_name, b.file_data));
    }
    let mut files = Vec::new();
    for (name, data) in sent {
        let data = base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .map_err(|_| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("{name} did not arrive whole"),
                )
            })?;
        files.push((name, data));
    }
    match h
        .compose_sealed(&b.to, &b.subject, &b.body, files, b.sealed)
        .await
    {
        Ok(v) => Ok(Json(v)),
        Err(e) => Err((StatusCode::BAD_REQUEST, e.plain())),
    }
}

#[derive(Deserialize)]
struct IdBody {
    id: String,
}

async fn delete_one(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Json(b): Json<IdBody>,
) -> Result<Json<Value>, StatusCode> {
    let h = handle(&slot).await?;
    // A waiting header (Radio+, not fetched yet) is hidden here only.
    let ok = h.store.delete(&b.id).map_err(store_err)?
        | h.store.delete_waiting(&b.id).map_err(store_err)?;
    Ok(Json(json!({ "ok": ok })))
}

/// Retry a Failed mail. `ok` is false when it is not Failed.
async fn retry_one(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Json(b): Json<IdBody>,
) -> Result<Json<Value>, StatusCode> {
    let h = handle(&slot).await?;
    let ok = h.retry(&b.id).await.map_err(store_err)?;
    Ok(Json(json!({ "ok": ok })))
}

/// Stop a mail mid-send (QA #365).
async fn cancel_one(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Json(b): Json<IdBody>,
) -> Result<Json<Value>, StatusCode> {
    let h = handle(&slot).await?;
    let ok = h.cancel(&b.id).map_err(store_err)?;
    Ok(Json(json!({ "ok": ok })))
}

async fn check(
    axum::Extension(slot): axum::Extension<MailSlot>,
) -> Result<Json<Value>, StatusCode> {
    let h = handle(&slot).await?;
    h.check_list().await.map_err(store_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct GetBody {
    ids: Vec<String>,
}

async fn get_msgs(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Json(b): Json<GetBody>,
) -> Result<Json<Value>, StatusCode> {
    let h = handle(&slot).await?;
    h.check_get(b.ids).await.map_err(store_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct CopyBody {
    address: String,
}

async fn copy_set(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Json(b): Json<CopyBody>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let h = handle(&slot)
        .await
        .map_err(|s| (s, "mail starting".into()))?;
    h.set_copy(&b.address)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.plain()))
}

#[derive(Deserialize)]
struct CodeBody {
    code: String,
}

async fn copy_confirm(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Json(b): Json<CodeBody>,
) -> Result<Json<Value>, StatusCode> {
    let h = handle(&slot).await?;
    let (ok, hub) = h.confirm_copy(&b.code).await.map_err(store_err)?;
    let call = h.cfg.lock().callsign.clone();
    let state = h.store.copy(&call).map(|c| c.state).unwrap_or_default();
    Ok(Json(json!({ "ok": ok, "hub": hub, "state": state })))
}

#[derive(Deserialize)]
struct GatewayBody {
    #[serde(default)]
    gateway: String,
    auto: bool,
}

/// Setup changed the mail gateway (#274): apply it to the running station.
/// Memory only. Setup has saved wcr.toml already.
async fn gateway_set(
    axum::Extension(slot): axum::Extension<MailSlot>,
    Json(b): Json<GatewayBody>,
) -> Result<Json<Value>, StatusCode> {
    let h = handle(&slot).await?;
    h.set_gateway(&b.gateway, b.auto).await;
    Ok(Json(h.tab_json()))
}

fn store_err(_: crate::error::Error) -> StatusCode {
    StatusCode::INTERNAL_SERVER_ERROR
}
