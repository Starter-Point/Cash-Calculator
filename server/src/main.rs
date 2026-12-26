//! Сервер калькулятора купюр: віддає PWA з `public/` і API `/api`.
//! База — Google Таблиця (service account), вхід — Cloudflare Access.

mod auth;
mod error;
mod google;
mod snapshots;
mod store;
mod users;

use std::{
    io::IsTerminal,
    sync::{Arc, OnceLock},
    time::Duration,
};

use axum::{
    http::{header, HeaderValue},
    routing::{get, patch, post},
    Router,
};
use tower_http::{services::ServeDir, set_header::SetResponseHeaderLayer};
use tracing_subscriber::EnvFilter;

use crate::{
    error::{ApiError, ApiResult},
    store::Store,
};

#[derive(Clone)]
pub struct AppState {
    /// порожнє, доки таблиця не підключена (нема ключа, Google недоступний)
    store: Arc<OnceLock<Arc<Store>>>,
    /// порожнє, якщо не задано CF_ACCESS_TEAM / CF_ACCESS_AUD — тоді API не пускає нікого
    access: Option<Arc<auth::Access>>,
}

impl AppState {
    pub fn store(&self) -> ApiResult<&Store> {
        self.store.get().map(Arc::as_ref).ok_or_else(ApiError::unavailable)
    }
}

/// Непорожня змінна оточення.
pub fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_ansi(std::io::stdout().is_terminal())
        .init();

    let access = match (env("CF_ACCESS_TEAM"), env("CF_ACCESS_AUD")) {
        (Some(team), Some(aud)) => Some(Arc::new(auth::Access::new(&team, &aud))),
        _ => {
            tracing::warn!("CF_ACCESS_TEAM / CF_ACCESS_AUD не задано — вхід вимкнено");
            None
        }
    };
    let state = AppState { store: Arc::new(OnceLock::new()), access };
    // PWA працює й без таблиці: підключаємось у фоні, поки не вийде
    tokio::spawn(connect(state.store.clone()));

    let api = Router::new()
        .route("/auth/login", get(auth::login))
        .route("/me", get(auth::me))
        .route("/users", get(users::list).post(users::create))
        .route("/users/{id}", patch(users::update))
        .route("/snapshots", post(snapshots::push).get(snapshots::list))
        .route("/snapshots/latest", get(snapshots::latest))
        .route("/snapshots/{id}", get(snapshots::get_one).delete(snapshots::remove))
        .fallback(|| async { ApiError::not_found() });

    let public_dir = env("PUBLIC_DIR").unwrap_or_else(|| "public".into());
    let app = Router::new()
        .nest("/api", api)
        .fallback_service(ServeDir::new(public_dir))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .with_state(state);

    let bind = env("BIND").unwrap_or_else(|| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&bind).await.expect("bind");
    tracing::info!("слухаю на {bind}");
    axum::serve(listener, app).with_graceful_shutdown(shutdown()).await.expect("server");
}

async fn connect(cell: Arc<OnceLock<Arc<Store>>>) {
    loop {
        match open_store().await {
            Ok(store) => {
                let _ = cell.set(Arc::new(store));
                tracing::info!("таблицю підключено");
                return;
            }
            Err(e) => {
                tracing::warn!("таблиця недоступна: {e}; повтор за 30 с");
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        }
    }
}

async fn open_store() -> Result<Store, String> {
    let spreadsheet = env("SPREADSHEET_ID").ok_or("не задано SPREADSHEET_ID")?;
    let key_path = env("GOOGLE_SA_KEY").unwrap_or_else(|| "secrets/google-sa.json".into());
    let sheets = google::Sheets::new(&key_path, &spreadsheet).map_err(|e| e.to_string())?;
    let email = sheets.email().to_string();
    let ttl = env("CACHE_TTL_SECS").and_then(|v| v.parse().ok()).unwrap_or(15);
    let store = Store::new(sheets, Duration::from_secs(ttl));
    store
        .init()
        .await
        .map_err(|e| format!("{e} — чи надано доступ до таблиці для {email}?"))?;
    users::seed_admin(&store).await.map_err(|e| e.to_string())?;
    Ok(store)
}

async fn shutdown() {
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term => {}
    }
}
