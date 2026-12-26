use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;

use crate::{
    auth::{AuthUser, PublicUser},
    env,
    error::{text_field, ApiError, ApiResult},
    google,
    store::{NewUser, Store, User},
    AppState,
};

const ROLES: [&str; 3] = ["cashier", "admin", "disabled"];

fn admin_only(me: &User) -> ApiResult<()> {
    if me.is_admin() {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

/// `GET /api/users` — лише адмін.
pub async fn list(State(st): State<AppState>, AuthUser(me): AuthUser) -> ApiResult<Json<Vec<PublicUser>>> {
    admin_only(&me)?;
    Ok(Json(st.store()?.users().await?.iter().map(PublicUser::from).collect()))
}

#[derive(Deserialize)]
pub struct CreateUser {
    email: String,
    role: Option<String>,
    branch: Option<String>,
}

/// `POST /api/users` — лише адмін. Людина входить кодом, що прийде на цю пошту.
pub async fn create(
    State(st): State<AppState>,
    AuthUser(me): AuthUser,
    Json(req): Json<CreateUser>,
) -> ApiResult<(StatusCode, Json<PublicUser>)> {
    admin_only(&me)?;
    let email = valid_email(&req.email)?;
    let role = role_field(req.role)?.unwrap_or_else(|| "cashier".into());
    let branch = text_field(req.branch, 64, "точка")?;
    need_branch(&role, &branch)?;
    match st.store()?.create_user(NewUser { email, role, branch }).await? {
        Some(u) => Ok((StatusCode::CREATED, Json(PublicUser::from(&u)))),
        None => Err(ApiError::conflict("Така пошта вже є")),
    }
}

#[derive(Deserialize)]
pub struct UpdateUser {
    role: Option<String>,
    branch: Option<String>,
}

/// `PATCH /api/users/{id}` — лише адмін: роль (`disabled` — вимкнути) і точка.
pub async fn update(
    State(st): State<AppState>,
    AuthUser(me): AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<UpdateUser>,
) -> ApiResult<Json<PublicUser>> {
    admin_only(&me)?;
    let role = role_field(req.role)?;
    if id == me.id && role.as_deref().is_some_and(|r| r != me.role) {
        return Err(ApiError::bad_request("Свою роль змінити не можна"));
    }
    let branch = req.branch.map(|b| text_field(Some(b), 64, "точка")).transpose()?;
    let store = st.store()?;
    let current = store.users().await?.into_iter().find(|u| u.id == id).ok_or_else(ApiError::not_found)?;
    let new_role = role.clone().unwrap_or(current.role);
    need_branch(&new_role, branch.as_deref().unwrap_or(&current.branch))?;
    let updated = store
        .update_user(id, move |u| {
            if let Some(r) = role {
                u.role = r;
            }
            if let Some(b) = branch {
                u.branch = b;
            }
        })
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(PublicUser::from(&updated)))
}

fn role_field(role: Option<String>) -> ApiResult<Option<String>> {
    let role = text_field(role, 16, "роль")?;
    if role.is_empty() {
        return Ok(None);
    }
    if !ROLES.contains(&role.as_str()) {
        return Err(ApiError::bad_request("Роль: cashier, admin або disabled"));
    }
    Ok(Some(role))
}

fn need_branch(role: &str, branch: &str) -> ApiResult<()> {
    if role == "cashier" && branch.is_empty() {
        return Err(ApiError::bad_request("Для касира вкажи точку"));
    }
    Ok(())
}

fn valid_email(raw: &str) -> ApiResult<String> {
    let email = raw.trim().to_lowercase();
    let ok = email.len() <= 254
        && !email.chars().any(char::is_whitespace)
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && !domain.contains('@')
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        });
    if ok {
        Ok(email)
    } else {
        Err(ApiError::bad_request("Некоректна пошта"))
    }
}

/// Перший адмін з `ADMIN_EMAIL`, якщо в таблиці ще нема користувачів.
pub async fn seed_admin(store: &Store) -> google::Result<()> {
    if store.has_users().await? {
        return Ok(());
    }
    let Some(email) = env("ADMIN_EMAIL").map(|e| e.to_lowercase()) else {
        tracing::warn!("у таблиці нема користувачів, а ADMIN_EMAIL не задано");
        return Ok(());
    };
    let new = NewUser { email: email.clone(), role: "admin".into(), branch: env("ADMIN_BRANCH").unwrap_or_default() };
    store.create_user(new).await?;
    tracing::info!("створено першого адміна {email}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_email() {
        assert_eq!(valid_email(" Olena@Mail.COM ").unwrap(), "olena@mail.com");
        for bad in ["", "olena", "@mail.com", "olena@mail", "olena@.com", "o l@mail.com", "a@b@c.com", "olena@mail.com."] {
            assert!(valid_email(bad).is_err(), "{bad}");
        }
    }
}
