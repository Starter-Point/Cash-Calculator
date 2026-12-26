//! Мінімальний клієнт Google Sheets API v4 від імені service account.

use std::time::{Duration, Instant};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

const API: &str = "https://sheets.googleapis.com/v4/spreadsheets";
const SCOPE: &str = "https://www.googleapis.com/auth/spreadsheets";

#[derive(Debug)]
pub struct SheetsError(String);

impl std::fmt::Display for SheetsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn fail(msg: impl std::fmt::Display) -> SheetsError {
    SheetsError(msg.to_string())
}

pub type Result<T> = std::result::Result<T, SheetsError>;
/// Рядки діапазону; кожна клітинка — JSON-значення (UNFORMATTED_VALUE).
pub type Rows = Vec<Vec<Value>>;

#[derive(Deserialize)]
struct KeyFile {
    client_email: String,
    private_key: String,
    token_uri: String,
}

#[derive(Serialize)]
struct Assertion<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    iat: i64,
    exp: i64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
}

pub struct Sheets {
    http: reqwest::Client,
    base: String,
    email: String,
    token_uri: String,
    key: EncodingKey,
    token: Mutex<Option<(String, Instant)>>,
}

impl Sheets {
    pub fn new(key_path: &str, spreadsheet_id: &str) -> Result<Self> {
        let raw = std::fs::read_to_string(key_path)
            .map_err(|e| fail(format!("ключ {key_path}: {e}")))?;
        let kf: KeyFile =
            serde_json::from_str(&raw).map_err(|e| fail(format!("ключ {key_path}: {e}")))?;
        let key = EncodingKey::from_rsa_pem(kf.private_key.as_bytes())
            .map_err(|e| fail(format!("private_key у {key_path}: {e}")))?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(fail)?;
        Ok(Self {
            http,
            base: format!("{API}/{spreadsheet_id}"),
            email: kf.client_email,
            token_uri: kf.token_uri,
            key,
            token: Mutex::new(None),
        })
    }

    pub fn email(&self) -> &str {
        &self.email
    }

    async fn token(&self) -> Result<String> {
        let mut slot = self.token.lock().await;
        if let Some((token, until)) = slot.as_ref() {
            if Instant::now() < *until {
                return Ok(token.clone());
            }
        }
        let now = chrono::Utc::now().timestamp();
        let claims = Assertion {
            iss: &self.email,
            scope: SCOPE,
            aud: &self.token_uri,
            iat: now,
            exp: now + 3600,
        };
        let assertion =
            jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.key).map_err(fail)?;
        let resp = self
            .http
            .post(&self.token_uri)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", assertion.as_str()),
            ])
            .send()
            .await
            .map_err(fail)?;
        let t: TokenResponse = serde_json::from_value(read_json(resp).await?).map_err(fail)?;
        // запас 2 хв, щоб токен не протух посеред запиту
        let until = Instant::now() + Duration::from_secs(t.expires_in.saturating_sub(120));
        *slot = Some((t.access_token.clone(), until));
        Ok(t.access_token)
    }

    async fn call(&self, req: reqwest::RequestBuilder) -> Result<Value> {
        let token = self.token().await?;
        read_json(req.bearer_auth(token).send().await.map_err(fail)?).await
    }

    /// Назви аркушів у таблиці.
    pub async fn titles(&self) -> Result<Vec<String>> {
        let v = self
            .call(self.http.get(&self.base).query(&[("fields", "sheets.properties.title")]))
            .await?;
        Ok(v["sheets"]
            .as_array()
            .map(|sheets| {
                sheets
                    .iter()
                    .filter_map(|s| s["properties"]["title"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    pub async fn batch_update(&self, requests: Vec<Value>) -> Result<()> {
        let url = format!("{}:batchUpdate", self.base);
        self.call(self.http.post(url).json(&json!({ "requests": requests })))
            .await
            .map(|_| ())
    }

    /// Кілька діапазонів за один запит; результат — у тому ж порядку.
    pub async fn batch_get(&self, ranges: &[&str]) -> Result<Vec<Rows>> {
        let mut query: Vec<(&str, &str)> = ranges.iter().map(|r| ("ranges", *r)).collect();
        query.push(("valueRenderOption", "UNFORMATTED_VALUE"));
        let url = format!("{}/values:batchGet", self.base);
        let v = self.call(self.http.get(url).query(&query)).await?;
        let empty = Vec::new();
        let value_ranges = v["valueRanges"].as_array().unwrap_or(&empty);
        Ok((0..ranges.len()).map(|i| rows_of(value_ranges.get(i))).collect())
    }

    pub async fn get(&self, range: &str) -> Result<Rows> {
        let url = format!("{}/values/{}", self.base, enc(range));
        let v = self
            .call(self.http.get(url).query(&[("valueRenderOption", "UNFORMATTED_VALUE")]))
            .await?;
        Ok(rows_of(Some(&v)))
    }

    /// Дописує рядки після останнього заповненого; повертає номер першого доданого рядка.
    pub async fn append(&self, range: &str, rows: Rows) -> Result<Option<usize>> {
        let url = format!("{}/values/{}:append", self.base, enc(range));
        let v = self
            .call(
                self.http
                    .post(url)
                    // RAW: текст пишеться як є, «=…» не стане формулою
                    .query(&[("valueInputOption", "RAW"), ("insertDataOption", "INSERT_ROWS")])
                    .json(&json!({ "values": rows })),
            )
            .await?;
        Ok(v["updates"]["updatedRange"].as_str().and_then(first_row))
    }

    pub async fn update(&self, range: &str, rows: Rows) -> Result<()> {
        let url = format!("{}/values/{}", self.base, enc(range));
        self.call(
            self.http
                .put(url)
                .query(&[("valueInputOption", "RAW")])
                .json(&json!({ "values": rows })),
        )
        .await
        .map(|_| ())
    }
}

async fn read_json(resp: reqwest::Response) -> Result<Value> {
    let status = resp.status();
    let body = resp.text().await.map_err(fail)?;
    if !status.is_success() {
        let short: String = body.chars().take(300).collect();
        return Err(fail(format!("Google {status}: {short}")));
    }
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&body).map_err(fail)
}

fn rows_of(v: Option<&Value>) -> Rows {
    v.and_then(|v| v.get("values"))
        .and_then(Value::as_array)
        .map(|rows| rows.iter().map(|r| r.as_array().cloned().unwrap_or_default()).collect())
        .unwrap_or_default()
}

/// A1-діапазон у шляху URL: `users!A1:F` → `users%21A1%3AF`.
fn enc(range: &str) -> String {
    let mut out = String::with_capacity(range.len());
    for b in range.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `snapshots!A7:L7` → 7
fn first_row(range: &str) -> Option<usize> {
    let cells = range.rsplit('!').next()?;
    cells
        .trim_start_matches(|c: char| c.is_ascii_alphabetic())
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_helpers() {
        assert_eq!(enc("users!A2:F"), "users%21A2%3AF");
        assert_eq!(first_row("snapshots!A7:L7"), Some(7));
        assert_eq!(first_row("'snapshots'!A12:L12"), Some(12));
        assert_eq!(first_row("nonsense"), None);
    }
}
