mod auth;
mod config;
mod cpu;
mod miner;
mod stats;

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use miner::SharedStatus;
use tokio::sync::{watch, RwLock};

const DASHBOARD_HTML: &str = include_str!("../assets/dashboard.html");
const LOGIN_HTML: &str = include_str!("../assets/login.html");

/// Fonts ship inside the binary so the dashboard never calls a third party.
fn font(name: &str) -> Option<&'static [u8]> {
    match name {
        "ibm-plex-mono-400.woff2" => {
            Some(include_bytes!("../assets/fonts/ibm-plex-mono-400.woff2"))
        }
        "ibm-plex-mono-600.woff2" => {
            Some(include_bytes!("../assets/fonts/ibm-plex-mono-600.woff2"))
        }
        "martian-mono.woff2" => Some(include_bytes!("../assets/fonts/martian-mono.woff2")),
        _ => None,
    }
}

struct App {
    cfg: config::Config,
    status: SharedStatus,
    cache: stats::StatsCache,
    auth: auth::Auth,
}

type SharedApp = Arc<App>;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_target(false).init();

    let cfg = match config::Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration error: {e}");
            std::process::exit(1);
        }
    };

    let status: SharedStatus = Arc::new(RwLock::new(miner::MinerStatus::default()));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let supervisor = miner::spawn_supervisor(cfg.clone(), status.clone(), shutdown_rx);

    if cfg.dashboard_password.is_none() {
        tracing::info!("DASHBOARD_PASSWORD not set — dashboard is public (read-only)");
    }

    let app = Arc::new(App {
        auth: auth::Auth::new(cfg.dashboard_password.clone()),
        cache: stats::StatsCache::new(),
        status,
        cfg,
    });

    let router = Router::new()
        .route("/", get(index))
        .route("/health", get(health))
        .route("/fonts/{name}", get(fonts))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/stats", get(api_stats))
        .with_state(app.clone());

    let addr = format!("0.0.0.0:{}", app.cfg.port);
    tracing::info!("dashboard listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("failed to bind port");

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal(shutdown_tx))
        .await
        .expect("server error");

    // Wait for the supervisor to kill the miner before exiting.
    let _ = supervisor.await;
}

async fn shutdown_signal(tx: watch::Sender<bool>) {
    let ctrl_c = tokio::signal::ctrl_c();
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("failed to install SIGTERM handler");
    tokio::select! {
        _ = ctrl_c => {}
        _ = term.recv() => {}
    }
    tracing::info!("shutdown signal received");
    let _ = tx.send(true);
}

fn cookie_header(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::COOKIE).and_then(|v| v.to_str().ok())
}

async fn index(State(app): State<SharedApp>, headers: HeaderMap) -> Html<&'static str> {
    if app.auth.is_authorized(cookie_header(&headers)) {
        Html(DASHBOARD_HTML)
    } else {
        Html(LOGIN_HTML)
    }
}

/// Public on purpose: the login page needs the fonts before any session exists.
async fn fonts(Path(name): Path<String>) -> Response {
    match font(&name) {
        Some(bytes) => (
            [
                (header::CONTENT_TYPE, "font/woff2"),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn health(State(app): State<SharedApp>) -> Json<serde_json::Value> {
    let s = app.status.read().await;
    Json(serde_json::json!({
        "status": "ok",
        "miner": {
            "running": s.running,
            "pid": s.pid,
            "restarts": s.restarts,
            "uptime_seconds": s.started_at
                .filter(|_| s.running)
                .map(|t| t.elapsed().as_secs()),
            "last_error": s.last_error,
        }
    }))
}

#[derive(serde::Deserialize)]
struct LoginBody {
    password: String,
}

async fn login(State(app): State<SharedApp>, Json(body): Json<LoginBody>) -> Response {
    match app.auth.login(&body.password) {
        Some(_) => (
            StatusCode::OK,
            [(header::SET_COOKIE, app.auth.cookie())],
            Json(serde_json::json!({"ok": true})),
        )
            .into_response(),
        None => (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({"error": "wrong password"})),
        )
            .into_response(),
    }
}

/// File name of the miner binary: tells which build is hashing without
/// exposing a filesystem path on a dashboard that may be public.
fn engine_name(miner_bin: &str) -> &str {
    miner_bin.rsplit('/').next().unwrap_or(miner_bin)
}

async fn logout() -> Response {
    (
        StatusCode::OK,
        [(header::SET_COOKIE, auth::Auth::logout_cookie())],
        Json(serde_json::json!({"ok": true})),
    )
        .into_response()
}

async fn api_stats(State(app): State<SharedApp>, headers: HeaderMap) -> Response {
    if !app.auth.is_authorized(cookie_header(&headers)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let pool_wallet = app.cfg.uses_public_pool().then_some(app.cfg.wallet.as_str());
    let (pool, network) = app.cache.get(pool_wallet).await;
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);

    let s = app.status.read().await;
    Json(serde_json::json!({
        "miner": {
            "running": s.running,
            "restarts": s.restarts,
            "uptime_seconds": s.started_at
                .filter(|_| s.running)
                .map(|t| t.elapsed().as_secs()),
            "threads": app.cfg.threads(cores),
            "cores": cores,
            "power": app.cfg.power,
            "worker": app.cfg.stratum_user(),
            "pool_url": app.cfg.pool_url,
            "engine": engine_name(&app.cfg.miner_bin),
            "last_error": s.last_error,
        },
        "auth_required": app.auth.required(),
        "pool": pool,
        "network": network,
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_font_is_a_woff2_file() {
        for name in [
            "ibm-plex-mono-400.woff2",
            "ibm-plex-mono-600.woff2",
            "martian-mono.woff2",
        ] {
            let bytes = font(name).unwrap_or_else(|| panic!("{name} is not bundled"));
            assert_eq!(&bytes[..4], b"wOF2", "{name}");
        }
    }

    #[test]
    fn engine_name_is_the_file_name_only() {
        assert_eq!(engine_name("/usr/local/bin/cpuminer-avx2-sha"), "cpuminer-avx2-sha");
        assert_eq!(engine_name("minerd"), "minerd");
    }

    #[test]
    fn unknown_font_names_are_not_served() {
        assert!(font("../Cargo.toml").is_none());
        assert!(font("dashboard.html").is_none());
    }
}
