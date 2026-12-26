use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    auth::AuthUser,
    error::{text_field, ApiError, ApiResult},
    store::{kop_to_hrn, Inserted, NewSnap, Snap, User},
    AppState,
};

/// Ліміт клітинки Google Таблиці — 50 000 символів.
const MAX_PAYLOAD: usize = 45_000;

#[derive(Serialize)]
pub struct SnapOut {
    id: i64,
    client_id: String,
    user_id: i64,
    email: String,
    branch: String,
    register: String,
    label: String,
    /// гривні (з копійками)
    total: f64,
    pieces: i64,
    created_at: String,
}

impl From<&Snap> for SnapOut {
    fn from(s: &Snap) -> Self {
        Self {
            id: s.id,
            client_id: s.client_id.clone(),
            user_id: s.user_id,
            email: s.email.clone(),
            branch: s.branch.clone(),
            register: s.register.clone(),
            label: s.label.clone(),
            total: kop_to_hrn(s.total_kop),
            pieces: s.pieces,
            created_at: s.created_at.clone(),
        }
    }
}

#[derive(Serialize)]
pub struct SnapFull {
    #[serde(flatten)]
    snap: SnapOut,
    payload: Value,
}

#[derive(Deserialize)]
pub struct Push {
    client_id: Option<String>,
    branch: Option<String>,
    register: Option<String>,
    label: Option<String>,
    total: f64,
    pieces: i64,
    payload: Value,
}

/// `POST /api/snapshots`. Повтор із тим самим `client_id` не створює дубль.
pub async fn push(
    State(st): State<AppState>,
    AuthUser(me): AuthUser,
    Json(req): Json<Push>,
) -> ApiResult<(StatusCode, Json<SnapOut>)> {
    if !req.payload.is_object() {
        return Err(ApiError::bad_request("payload має бути обʼєктом"));
    }
    if !req.total.is_finite() || !(0.0..=1e12).contains(&req.total) || req.pieces < 0 {
        return Err(ApiError::bad_request("Некоректна сума або кількість"));
    }
    let payload = req.payload.to_string();
    if payload.len() > MAX_PAYLOAD {
        return Err(ApiError::bad_request("Знімок завеликий"));
    }
    let client_id = text_field(req.client_id, 64, "client_id")?;
    let client_id = if client_id.is_empty() { uuid::Uuid::new_v4().to_string() } else { client_id };
    // касир пише лише у свою точку; адмін може вказати будь-яку
    let branch = match text_field(req.branch, 64, "точка")? {
        b if me.is_admin() && !b.is_empty() => b,
        _ => me.branch.clone(),
    };
    let new = NewSnap {
        client_id,
        user_id: me.id,
        email: me.email.clone(),
        branch,
        register: text_field(req.register, 64, "каса")?,
        label: text_field(req.label, 120, "мітка")?,
        total_kop: (req.total * 100.0).round() as i64,
        pieces: req.pieces,
        payload,
    };
    match st.store()?.insert_snap(new).await? {
        Inserted::Created(s) => Ok((StatusCode::CREATED, Json(SnapOut::from(&s)))),
        Inserted::Existing(s) => Ok((StatusCode::OK, Json(SnapOut::from(&s)))),
        Inserted::Conflict => Err(ApiError::conflict("Цей client_id уже належить іншому знімку")),
    }
}

#[derive(Deserialize)]
pub struct Filter {
    branch: Option<String>,
    register: Option<String>,
    limit: Option<usize>,
}

impl Filter {
    /// Касир бачить лише свою точку; адмін — вказану або всі.
    fn branch(&self, me: &User) -> Option<String> {
        if me.is_admin() {
            non_empty(&self.branch)
        } else {
            Some(me.branch.clone())
        }
    }
}

fn non_empty(v: &Option<String>) -> Option<String> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

fn visible(me: &User, s: &Snap) -> bool {
    me.is_admin() || s.branch == me.branch
}

/// `GET /api/snapshots?branch=&register=&limit=`
pub async fn list(
    State(st): State<AppState>,
    AuthUser(me): AuthUser,
    Query(f): Query<Filter>,
) -> ApiResult<Json<Vec<SnapOut>>> {
    let limit = f.limit.unwrap_or(50).clamp(1, 200);
    let snaps = st
        .store()?
        .snaps(f.branch(&me).as_deref(), non_empty(&f.register).as_deref(), limit)
        .await?;
    Ok(Json(snaps.iter().map(SnapOut::from).collect()))
}

/// `GET /api/snapshots/latest?branch=&register=`
pub async fn latest(
    State(st): State<AppState>,
    AuthUser(me): AuthUser,
    Query(f): Query<Filter>,
) -> ApiResult<Json<SnapFull>> {
    let snap = st
        .store()?
        .snaps(f.branch(&me).as_deref(), non_empty(&f.register).as_deref(), 1)
        .await?
        .into_iter()
        .next()
        .ok_or_else(ApiError::not_found)?;
    full(&st, snap).await
}

/// `GET /api/snapshots/{id}`
pub async fn get_one(
    State(st): State<AppState>,
    AuthUser(me): AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<Json<SnapFull>> {
    let snap = st
        .store()?
        .snap(id)
        .await?
        .filter(|s| visible(&me, s))
        .ok_or_else(ApiError::not_found)?;
    full(&st, snap).await
}

async fn full(st: &AppState, snap: Snap) -> ApiResult<Json<SnapFull>> {
    let payload = st.store()?.payload(&snap).await?.ok_or_else(ApiError::not_found)?;
    Ok(Json(SnapFull { snap: SnapOut::from(&snap), payload }))
}

/// `DELETE /api/snapshots/{id}` — власник або адмін. Рядок лишається, ставиться `deleted_at`.
pub async fn remove(
    State(st): State<AppState>,
    AuthUser(me): AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let store = st.store()?;
    let snap = store
        .snap(id)
        .await?
        .filter(|s| visible(&me, s))
        .ok_or_else(ApiError::not_found)?;
    if !me.is_admin() && snap.user_id != me.id {
        return Err(ApiError::forbidden());
    }
    if !store.delete_snap(id).await? {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}
