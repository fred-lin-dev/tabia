//! API HTTP et fichiers de l'interface, embarqués dans l'exécutable.

use std::sync::{Arc, Mutex, MutexGuard};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use chrono::Utc;
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::json;

use crate::{
    chess::Side,
    store::{Review, Store},
};

pub type Shared = Arc<Mutex<Store>>;

#[derive(RustEmbed)]
#[folder = "web/dist"]
struct Web;

struct Error(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Error {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        // Une panne de la base est de notre fait ; le reste vient de la requête.
        let status = if self.0.is::<rusqlite::Error>() {
            eprintln!("erreur : {:#}", self.0);
            StatusCode::INTERNAL_SERVER_ERROR
        } else {
            StatusCode::BAD_REQUEST
        };
        (status, Json(json!({ "error": format!("{:#}", self.0) }))).into_response()
    }
}

type Reply = Result<Response, Error>;

fn lock(s: &Shared) -> MutexGuard<'_, Store> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn router(store: Shared) -> Router {
    Router::new()
        .route("/api/stats", get(stats))
        .route("/api/settings", put(settings))
        .route("/api/line", get(line).post(add_line))
        .route("/api/move/delete", post(delete_move))
        .route("/api/note", put(note))
        .route("/api/queue", get(queue))
        .route("/api/review", post(review))
        .route("/api/import", post(import))
        .route("/api/export/{side}", get(export))
        .fallback(asset)
        .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
        .with_state(store)
}

async fn stats(State(s): State<Shared>) -> Reply {
    Ok(Json(lock(&s).stats(Utc::now())?).into_response())
}

#[derive(Deserialize)]
struct Settings {
    new_per_day: usize,
}

async fn settings(State(s): State<Shared>, Json(b): Json<Settings>) -> Reply {
    lock(&s).set_new_per_day(b.new_per_day)?;
    Ok(Json(json!({})).into_response())
}

#[derive(Deserialize)]
struct LineQuery {
    side: Side,
    #[serde(default)]
    moves: String,
}

async fn line(State(s): State<Shared>, Query(q): Query<LineQuery>) -> Reply {
    let moves: Vec<String> =
        q.moves.split(',').filter(|m| !m.is_empty()).map(Into::into).collect();
    Ok(Json(lock(&s).line(q.side, &moves)?).into_response())
}

#[derive(Deserialize)]
struct LineBody {
    side: Side,
    moves: Vec<String>,
}

async fn add_line(State(s): State<Shared>, Json(b): Json<LineBody>) -> Reply {
    Ok(Json(json!({ "added": lock(&s).add_line(b.side, &b.moves)? })).into_response())
}

#[derive(Deserialize)]
struct DeleteBody {
    side: Side,
    key: String,
    uci: String,
    #[serde(default)]
    dry_run: bool,
}

async fn delete_move(State(s): State<Shared>, Json(b): Json<DeleteBody>) -> Reply {
    let removed = lock(&s).delete_move(b.side, &b.key, &b.uci, b.dry_run)?;
    Ok(Json(json!({ "removed": removed })).into_response())
}

#[derive(Deserialize)]
struct NoteBody {
    side: Side,
    key: String,
    text: String,
}

async fn note(State(s): State<Shared>, Json(b): Json<NoteBody>) -> Reply {
    lock(&s).set_note(b.side, &b.key, &b.text)?;
    Ok(Json(json!({})).into_response())
}

#[derive(Deserialize)]
struct QueueQuery {
    side: Option<Side>,
}

async fn queue(State(s): State<Shared>, Query(q): Query<QueueQuery>) -> Reply {
    let sides = q.side.map_or(Side::BOTH.to_vec(), |s| vec![s]);
    Ok(Json(lock(&s).queue(&sides, Utc::now())?).into_response())
}

async fn review(State(s): State<Shared>, Json(b): Json<Review>) -> Reply {
    Ok(Json(lock(&s).review(&b, Utc::now())?).into_response())
}

#[derive(Deserialize)]
struct ImportBody {
    side: Side,
    pgn: String,
    max_moves: usize,
}

async fn import(State(s): State<Shared>, Json(b): Json<ImportBody>) -> Reply {
    let max_ply = b.max_moves.clamp(1, 200) * 2;
    Ok(Json(lock(&s).import(b.side, &b.pgn, max_ply)?).into_response())
}

async fn export(State(s): State<Shared>, Path(side): Path<Side>) -> Reply {
    let name = if side == Side::White { "blancs" } else { "noirs" };
    let headers = [
        (header::CONTENT_TYPE, "application/x-chess-pgn; charset=utf-8".to_string()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"tabia-{name}.pgn\"")),
    ];
    Ok((headers, lock(&s).export(side)?).into_response())
}

async fn asset(uri: Uri) -> Response {
    let path = match uri.path().trim_start_matches('/') {
        "" => "index.html",
        p => p,
    };
    let Some(file) = Web::get(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    // Vite met une empreinte dans les noms de assets/ : ils ne changent jamais.
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    (
        [(header::CONTENT_TYPE, mime.to_string()), (header::CACHE_CONTROL, cache.to_string())],
        file.data.into_owned(),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn call(app: &Router, method: &str, uri: &str, body: serde_json::Value) -> (u16, String) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn import_review_export_over_http() {
        let app = router(Arc::new(Mutex::new(Store::memory())));
        let body = json!({ "side": "white", "pgn": "1. d4 d5 2. c4 *", "max_moves": 20 });
        assert_eq!(call(&app, "POST", "/api/import", body).await.0, 200);

        let (_, q) = call(&app, "GET", "/api/queue?side=white", json!(null)).await;
        let q: serde_json::Value = serde_json::from_str(&q).unwrap();
        let c = &q["cards"][0];
        let body = json!({ "id": "x", "side": "white", "key": c["key"], "rating": 3,
                           "played": "d2d4", "version": c["version"] });
        assert_eq!(call(&app, "POST", "/api/review", body).await.1, r#"{"recorded":true}"#);

        let (_, pgn) = call(&app, "GET", "/api/export/white", json!(null)).await;
        assert!(pgn.contains("1. d4 d5 2. c4 *"), "{pgn}");
    }

    #[tokio::test]
    async fn illegal_move_is_a_clear_400() {
        let app = router(Arc::new(Mutex::new(Store::memory())));
        let (code, body) = call(&app, "GET", "/api/line?side=white&moves=e2e5", json!(null)).await;
        assert_eq!(code, 400);
        assert!(body.contains("coup illégal"), "{body}");
    }
}
