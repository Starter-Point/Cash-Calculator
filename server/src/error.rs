use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

use crate::google::SheetsError;

/// Помилка API: статус + текст українською (клієнт показує поле `error` як є).
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Потрібен вхід")
    }
    pub fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "Недостатньо прав")
    }
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "Не знайдено")
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }
    pub fn unavailable() -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, "Таблиця недоступна, спробуй пізніше")
    }
    pub fn internal() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Внутрішня помилка сервера")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

impl From<SheetsError> for ApiError {
    fn from(e: SheetsError) -> Self {
        tracing::error!("{e}");
        Self::unavailable()
    }
}

/// Обрізає пробіли й перевіряє довжину текстового поля.
pub fn text_field(value: Option<String>, max: usize, name: &str) -> ApiResult<String> {
    let v = value.unwrap_or_default().trim().to_string();
    if v.chars().count() > max {
        return Err(ApiError::bad_request(format!(
            "Поле «{name}» задовге (макс. {max} символів)"
        )));
    }
    Ok(v)
}
