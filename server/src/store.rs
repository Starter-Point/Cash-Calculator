//! Сховище поверх Google Таблиці: аркуші `users` і `snapshots`.
//!
//! Сервер тримає копію аркушів у памʼяті й перечитує таблицю, коли копія старша
//! за TTL, тож ручні правки в таблиці підхоплюються за кілька секунд.
//! Знімки не стираються: видалення ставить час у колонку `deleted_at`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::{Mutex, MutexGuard};

use crate::google::{Result, Sheets};

const USERS: &str = "users";
const SNAPS: &str = "snapshots";
const USER_COLS: [&str; 5] = ["id", "email", "role", "branch", "created_at"];
// payload — останній: кеш читає A:K без нього, а payload тягнемо лише для одного знімка.
const SNAP_COLS: [&str; 12] = [
    "id", "client_id", "created_at", "user_id", "email", "branch", "register", "label",
    "total", "pieces", "deleted_at", "payload",
];

#[derive(Clone, Debug)]
pub struct User {
    /// номер рядка в аркуші (1 — заголовок); 0 — невідомий
    row: usize,
    pub id: i64,
    /// пошта, якою людина входить через Cloudflare Access (малими літерами)
    pub email: String,
    /// `admin`, `cashier` або `disabled` (вимкнений — не може увійти)
    pub role: String,
    pub branch: String,
    pub created_at: String,
}

impl User {
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
    pub fn is_active(&self) -> bool {
        self.role == "admin" || self.role == "cashier"
    }
}

#[derive(Clone, Debug)]
pub struct Snap {
    /// номер рядка в аркуші (1 — заголовок); 0 — невідомий
    row: usize,
    pub id: i64,
    pub client_id: String,
    pub created_at: String,
    pub user_id: i64,
    pub email: String,
    pub branch: String,
    pub register: String,
    pub label: String,
    pub total_kop: i64,
    pub pieces: i64,
    deleted: bool,
}

pub struct NewUser {
    pub email: String,
    pub role: String,
    pub branch: String,
}

pub struct NewSnap {
    pub client_id: String,
    pub user_id: i64,
    pub email: String,
    pub branch: String,
    pub register: String,
    pub label: String,
    pub total_kop: i64,
    pub pieces: i64,
    pub payload: String,
}

pub enum Inserted {
    Created(Snap),
    /// повтор із офлайн-черги: знімок із таким client_id уже є
    Existing(Snap),
    /// client_id належить знімку іншого користувача
    Conflict,
}

#[derive(Default)]
struct Cache {
    users: Vec<User>,
    snaps: Vec<Snap>,
    loaded: Option<Instant>,
}

pub struct Store {
    sheets: Sheets,
    ttl: Duration,
    cache: Mutex<Cache>,
}

impl Store {
    pub fn new(sheets: Sheets, ttl: Duration) -> Self {
        Self { sheets, ttl, cache: Mutex::new(Cache::default()) }
    }

    /// Створює аркуші й заголовки, яких бракує, і читає дані.
    pub async fn init(&self) -> Result<()> {
        let titles = self.sheets.titles().await?;
        let missing: Vec<Value> = [USERS, SNAPS]
            .iter()
            .filter(|name| !titles.iter().any(|t| t == *name))
            .map(|name| {
                json!({ "addSheet": { "properties": {
                    "title": name, "gridProperties": { "frozenRowCount": 1 }
                }}})
            })
            .collect();
        if !missing.is_empty() {
            self.sheets.batch_update(missing).await?;
        }
        self.ensure_header(USERS, &USER_COLS).await?;
        self.ensure_header(SNAPS, &SNAP_COLS).await?;
        self.fresh(true).await.map(|_| ())
    }

    async fn ensure_header(&self, sheet: &str, cols: &[&str]) -> Result<()> {
        let rows = self.sheets.get(&format!("{sheet}!1:1")).await?;
        let current: Vec<String> = rows.first().map(|r| r.iter().map(cell_str).collect()).unwrap_or_default();
        if current.iter().all(String::is_empty) {
            let header = cols.iter().map(|c| json!(c)).collect();
            self.sheets.update(&format!("{sheet}!A1"), vec![header]).await?;
        } else if current != cols {
            tracing::warn!("аркуш {sheet}: заголовок {current:?} не збігається з очікуваним {cols:?}");
        }
        Ok(())
    }

    /// Кеш, перечитаний з таблиці, якщо він застарів (або `force`).
    async fn fresh(&self, force: bool) -> Result<MutexGuard<'_, Cache>> {
        let mut c = self.cache.lock().await;
        if force || c.loaded.is_none_or(|t| t.elapsed() > self.ttl) {
            let users_range = format!("{USERS}!A2:E");
            let snaps_range = format!("{SNAPS}!A2:K");
            let mut data = self.sheets.batch_get(&[users_range.as_str(), snaps_range.as_str()]).await?;
            let snaps = data.pop().unwrap_or_default();
            let users = data.pop().unwrap_or_default();
            c.users = users.iter().enumerate().filter_map(|(i, r)| parse_user(i + 2, r)).collect();
            c.snaps = snaps.iter().enumerate().filter_map(|(i, r)| parse_snap(i + 2, r)).collect();
            c.loaded = Some(Instant::now());
        }
        Ok(c)
    }

    // ---------- користувачі ----------

    pub async fn has_users(&self) -> Result<bool> {
        Ok(!self.fresh(false).await?.users.is_empty())
    }

    pub async fn user_by_id(&self, id: i64) -> Result<Option<User>> {
        Ok(self.fresh(false).await?.users.iter().find(|u| u.id == id).cloned())
    }

    pub async fn user_by_email(&self, email: &str) -> Result<Option<User>> {
        Ok(self.fresh(false).await?.users.iter().find(|u| same_email(&u.email, email)).cloned())
    }

    pub async fn users(&self) -> Result<Vec<User>> {
        let mut out = self.fresh(false).await?.users.clone();
        out.sort_by_key(|u| u.id);
        Ok(out)
    }

    /// `None` — така пошта вже є.
    pub async fn create_user(&self, new: NewUser) -> Result<Option<User>> {
        let mut c = self.fresh(true).await?;
        if c.users.iter().any(|u| same_email(&u.email, &new.email)) {
            return Ok(None);
        }
        let mut user = User {
            row: 0,
            id: c.users.iter().map(|u| u.id).max().unwrap_or(0) + 1,
            email: new.email.to_lowercase(),
            role: new.role,
            branch: new.branch,
            created_at: now(),
        };
        user.row = self.sheets.append(&format!("{USERS}!A:E"), vec![user_row(&user)]).await?.unwrap_or(0);
        c.users.push(user.clone());
        Ok(Some(user))
    }

    /// Змінює користувача й переписує його рядок. `None` — такого нема.
    pub async fn update_user(&self, id: i64, apply: impl FnOnce(&mut User) + Send) -> Result<Option<User>> {
        let mut c = self.fresh(true).await?;
        let Some(cached) = c.users.iter_mut().find(|u| u.id == id) else {
            return Ok(None);
        };
        let mut user = cached.clone();
        apply(&mut user);
        let row = user.row;
        self.sheets.update(&format!("{USERS}!A{row}:E{row}"), vec![user_row(&user)]).await?;
        *cached = user.clone();
        Ok(Some(user))
    }

    // ---------- знімки ----------

    /// Невидалені знімки, новіші спершу.
    pub async fn snaps(&self, branch: Option<&str>, register: Option<&str>, limit: usize) -> Result<Vec<Snap>> {
        let c = self.fresh(false).await?;
        let mut out: Vec<Snap> = c
            .snaps
            .iter()
            .filter(|s| {
                !s.deleted
                    && branch.is_none_or(|b| s.branch == b)
                    && register.is_none_or(|r| s.register == r)
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| b.id.cmp(&a.id));
        out.truncate(limit);
        Ok(out)
    }

    pub async fn snap(&self, id: i64) -> Result<Option<Snap>> {
        Ok(self.fresh(false).await?.snaps.iter().find(|s| s.id == id && !s.deleted).cloned())
    }

    /// Payload одного знімка. Рядок звіряємо за id: таблицю могли правити руками.
    pub async fn payload(&self, snap: &Snap) -> Result<Option<Value>> {
        let mut row = snap.row;
        for _ in 0..2 {
            if row >= 2 {
                let rows = self.sheets.get(&format!("{SNAPS}!A{row}:L{row}")).await?;
                if let Some(r) = rows.first().filter(|r| cell_i64(r.first()) == Some(snap.id)) {
                    let raw = r.get(11).map(cell_str).unwrap_or_default();
                    return Ok(Some(serde_json::from_str(&raw).unwrap_or(Value::Null)));
                }
            }
            // рядок зсунувся — перечитуємо таблицю й шукаємо знову
            row = match self.fresh(true).await?.snaps.iter().find(|s| s.id == snap.id) {
                Some(s) => s.row,
                None => return Ok(None),
            };
        }
        Ok(None)
    }

    pub async fn insert_snap(&self, new: NewSnap) -> Result<Inserted> {
        let mut c = self.fresh(false).await?;
        if let Some(s) = c.snaps.iter().find(|s| s.client_id == new.client_id) {
            return Ok(if s.user_id == new.user_id { Inserted::Existing(s.clone()) } else { Inserted::Conflict });
        }
        let mut snap = Snap {
            row: 0,
            id: c.snaps.iter().map(|s| s.id).max().unwrap_or(0) + 1,
            client_id: new.client_id,
            created_at: now(),
            user_id: new.user_id,
            email: new.email,
            branch: new.branch,
            register: new.register,
            label: new.label,
            total_kop: new.total_kop,
            pieces: new.pieces,
            deleted: false,
        };
        let row = vec![
            json!(snap.id),
            json!(snap.client_id),
            json!(snap.created_at),
            json!(snap.user_id),
            json!(snap.email),
            json!(snap.branch),
            json!(snap.register),
            json!(snap.label),
            json!(kop_to_hrn(snap.total_kop)),
            json!(snap.pieces),
            json!(""),
            json!(new.payload),
        ];
        snap.row = self.sheets.append(&format!("{SNAPS}!A:L"), vec![row]).await?.unwrap_or(0);
        c.snaps.push(snap.clone());
        Ok(Inserted::Created(snap))
    }

    /// `false` — знімка нема (або вже видалений).
    pub async fn delete_snap(&self, id: i64) -> Result<bool> {
        let mut c = self.fresh(true).await?;
        let Some(s) = c.snaps.iter_mut().find(|s| s.id == id && !s.deleted) else {
            return Ok(false);
        };
        self.sheets.update(&format!("{SNAPS}!K{}", s.row), vec![vec![json!(now())]]).await?;
        s.deleted = true;
        Ok(true)
    }
}

/// Поточний час у Києві, RFC 3339: `2026-09-26T10:12:00+03:00`.
pub fn now() -> String {
    chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Kyiv)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

pub fn kop_to_hrn(kop: i64) -> f64 {
    kop as f64 / 100.0
}

fn user_row(u: &User) -> Vec<Value> {
    vec![json!(u.id), json!(u.email), json!(u.role), json!(u.branch), json!(u.created_at)]
}

fn same_email(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn cell_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.as_i64().map(|i| i.to_string()).unwrap_or_else(|| n.to_string()),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn cell_i64(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn cell_f64(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().replace(',', ".").parse().ok(),
        _ => None,
    }
}

fn text(r: &[Value], i: usize) -> String {
    r.get(i).map(cell_str).unwrap_or_default()
}

fn parse_user(row: usize, r: &[Value]) -> Option<User> {
    let email = text(r, 1).to_lowercase();
    if email.is_empty() {
        return None;
    }
    Some(User {
        row,
        id: cell_i64(r.first())?,
        email,
        role: text(r, 2),
        branch: text(r, 3),
        created_at: text(r, 4),
    })
}

fn parse_snap(row: usize, r: &[Value]) -> Option<Snap> {
    Some(Snap {
        row,
        id: cell_i64(r.first())?,
        client_id: text(r, 1),
        created_at: text(r, 2),
        user_id: cell_i64(r.get(3)).unwrap_or(0),
        email: text(r, 4),
        branch: text(r, 5),
        register: text(r, 6),
        label: text(r, 7),
        total_kop: (cell_f64(r.get(8)).unwrap_or(0.0) * 100.0).round() as i64,
        pieces: cell_i64(r.get(9)).unwrap_or(0),
        deleted: !text(r, 10).is_empty(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rows_from_sheet() {
        let r = vec![json!(3), json!("c-1"), json!("2026-09-26T10:00:00+03:00"), json!(2), json!("olena@x.ua"),
                     json!("Київ-5"), json!("Каса 1"), json!("вечір"), json!(1234.5), json!(17), json!("")];
        let s = parse_snap(4, &r).unwrap();
        assert_eq!((s.row, s.id, s.total_kop, s.pieces, s.deleted), (4, 3, 123_450, 17, false));
        assert!(parse_snap(5, &[json!(""), json!("x")]).is_none());

        let u = parse_user(3, &[json!("7"), json!(" Boss@Mail.com "), json!("admin"), json!("")]).unwrap();
        assert!(u.is_admin() && u.is_active() && u.id == 7 && u.row == 3 && u.email == "boss@mail.com");
        assert!(parse_user(4, &[json!(8), json!("")]).is_none());
        let off = parse_user(5, &[json!(9), json!("olena@x.ua"), json!("disabled"), json!("Київ-5")]).unwrap();
        assert!(!off.is_active() && !off.is_admin());
    }
}
