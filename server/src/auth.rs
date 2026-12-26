//! Вхід через Cloudflare Access (код на пошту).
//!
//! `/api` закритий застосунком Access: хто пройшов вхід, з тим Cloudflare шле заголовок
//! `Cf-Access-Jwt-Assertion` — JWT, підписаний ключами команди. Сервер перевіряє підпис,
//! `aud` і `iss`, бере з токена пошту й шукає її в аркуші `users`: роль і точку вирішує таблиця.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use axum::{
    extract::FromRequestParts,
    http::{request::Parts, StatusCode},
    response::Redirect,
    Json,
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::{
    error::{ApiError, ApiResult},
    store::User,
    AppState,
};

const JWT_HEADER: &str = "cf-access-jwt-assertion";
/// невідомий `kid` (Cloudflare міняє ключі) — перечитуємо ключі не частіше за це
const REFETCH_AFTER: Duration = Duration::from_secs(30);

pub struct Access {
    certs_url: String,
    issuer: String,
    aud: String,
    http: reqwest::Client,
    keys: Mutex<Keys>,
}

#[derive(Default)]
struct Keys {
    by_kid: HashMap<String, DecodingKey>,
    fetched: Option<Instant>,
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kid: String,
    kty: String,
    #[serde(default)]
    n: String,
    #[serde(default)]
    e: String,
}

#[derive(Deserialize)]
struct Claims {
    #[serde(default)]
    email: String,
    /// у service token пошти нема — лише Client ID
    #[serde(default)]
    common_name: String,
}

impl Access {
    /// `team` — `example` або `example.cloudflareaccess.com`; `aud` — Application Audience tag.
    pub fn new(team: &str, aud: &str) -> Self {
        let host = if team.contains('.') { team.to_string() } else { format!("{team}.cloudflareaccess.com") };
        Self {
            certs_url: format!("https://{host}/cdn-cgi/access/certs"),
            issuer: format!("https://{host}"),
            aud: aud.to_string(),
            http: reqwest::Client::builder().timeout(Duration::from_secs(10)).build().expect("http client"),
            keys: Mutex::new(Keys::default()),
        }
    }

    /// Пошта (малими літерами) з перевіреного токена.
    async fn identity(&self, token: &str) -> ApiResult<String> {
        let kid = jsonwebtoken::decode_header(token)
            .ok()
            .filter(|h| h.alg == Algorithm::RS256)
            .and_then(|h| h.kid)
            .ok_or_else(ApiError::unauthorized)?;
        let key = self.key(&kid).await?.ok_or_else(ApiError::unauthorized)?;
        let mut v = Validation::new(Algorithm::RS256);
        v.set_audience(&[&self.aud]);
        v.set_issuer(&[&self.issuer]);
        let claims = jsonwebtoken::decode::<Claims>(token, &key, &v)
            .map_err(|e| {
                tracing::warn!("Access JWT: {e}");
                ApiError::unauthorized()
            })?
            .claims;
        let id = if claims.email.is_empty() { claims.common_name } else { claims.email };
        let id = id.trim().to_lowercase();
        if id.is_empty() {
            return Err(ApiError::unauthorized());
        }
        Ok(id)
    }

    async fn key(&self, kid: &str) -> ApiResult<Option<DecodingKey>> {
        let mut keys = self.keys.lock().await;
        if !keys.by_kid.contains_key(kid) && keys.fetched.is_none_or(|t| t.elapsed() > REFETCH_AFTER) {
            match self.fetch().await {
                Ok(by_kid) => *keys = Keys { by_kid, fetched: Some(Instant::now()) },
                Err(e) => {
                    tracing::error!("ключі Access ({}): {e}", self.certs_url);
                    if keys.by_kid.is_empty() {
                        return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "Не вдалося перевірити вхід, спробуй пізніше"));
                    }
                }
            }
        }
        Ok(keys.by_kid.get(kid).cloned())
    }

    async fn fetch(&self) -> Result<HashMap<String, DecodingKey>, String> {
        let jwks: Jwks = self
            .http
            .get(&self.certs_url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        Ok(jwks
            .keys
            .into_iter()
            .filter(|k| k.kty == "RSA")
            .filter_map(|k| Some((k.kid, DecodingKey::from_rsa_components(&k.n, &k.e).ok()?)))
            .collect())
    }
}

/// Користувач — те, що бачить клієнт.
#[derive(Serialize)]
pub struct PublicUser {
    id: i64,
    email: String,
    role: String,
    branch: String,
    created_at: String,
}

impl From<&User> for PublicUser {
    fn from(u: &User) -> Self {
        Self {
            id: u.id,
            email: u.email.clone(),
            role: u.role.clone(),
            branch: u.branch.clone(),
            created_at: u.created_at.clone(),
        }
    }
}

/// Екстрактор: активний користувач, чия пошта прийшла в JWT від Cloudflare Access.
pub struct AuthUser(pub User);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        let access = st
            .access
            .as_deref()
            .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "Вхід не налаштовано на сервері"))?;
        let token = parts
            .headers
            .get(JWT_HEADER)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(ApiError::unauthorized)?;
        let email = access.identity(token).await?;
        match st.store()?.user_by_email(&email).await? {
            Some(u) if u.is_active() => Ok(AuthUser(u)),
            Some(_) => Err(ApiError::new(StatusCode::FORBIDDEN, format!("Акаунт {email} вимкнено — звернись до адміна"))),
            None => Err(ApiError::new(
                StatusCode::FORBIDDEN,
                format!("Пошти {email} нема серед касирів — попроси адміна додати"),
            )),
        }
    }
}

/// `GET /api/auth/login`: сюди веде кнопка «Увійти». Access спершу питає код із пошти,
/// а після входу пускає запит — повертаємо людину в застосунок.
pub async fn login() -> Redirect {
    Redirect::to("/#login")
}

pub async fn me(AuthUser(user): AuthUser) -> Json<PublicUser> {
    Json(PublicUser::from(&user))
}
