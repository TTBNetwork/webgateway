//! Control-plane audit trail (U-05).
//!
//! Every mutating dashboard request is recorded after the handler returns, plus
//! login success/failure. Rows snapshot the username/role so deleting a user
//! does not erase history; service tokens have no users row, hence user_id is
//! nullable and intentionally not a foreign key.

use serde::Serialize;
use serde_json::Value;
use shared::database::Database;
use sqlx::{Postgres, QueryBuilder, Row};

use crate::auth::User;

/// Who performed the action. Username is always present; id/role are optional
/// for anonymous failed logins and service tokens.
pub struct Actor<'a> {
    pub id: Option<&'a str>,
    pub username: &'a str,
    pub role: Option<&'a str>,
}

impl<'a> Actor<'a> {
    pub fn from_user(user: &'a User) -> Self {
        Self {
            id: Some(&user.id),
            username: &user.username,
            role: Some(&user.role),
        }
    }

    pub fn anonymous(username: &'a str) -> Self {
        Self {
            id: None,
            username,
            role: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditLog {
    pub id: String,
    pub user_id: Option<String>,
    pub username: String,
    pub role: Option<String>,
    pub action: String,
    pub method: Option<String>,
    pub path: Option<String>,
    pub status: Option<i32>,
    pub address: Option<String>,
    pub details: Value,
    pub created_at: String,
}

/// Append one audit row. Callers usually ignore the result and only log it.
#[allow(clippy::too_many_arguments)]
pub async fn record(
    database: &Database,
    actor: Actor<'_>,
    action: &str,
    method: Option<&str>,
    path: Option<&str>,
    status: Option<i32>,
    address: Option<&str>,
    details: Value,
) -> anyhow::Result<()> {
    let id = crate::auth::random_id()?;
    sqlx::query(
        "INSERT INTO audit_logs
             (id, user_id, username, role, action, method, path, status, address, details)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::jsonb)",
    )
    .bind(&id)
    .bind(actor.id)
    .bind(actor.username)
    .bind(actor.role)
    .bind(action)
    .bind(method)
    .bind(path)
    .bind(status)
    .bind(address)
    .bind(details.to_string())
    .execute(database.pool())
    .await
    .map_err(|error| anyhow::anyhow!("failed to append the audit log: {error}"))?;
    Ok(())
}

/// Filters accepted by the panel. Text fields are trimmed by the caller.
#[derive(Debug, Default)]
pub struct AuditFilter<'a> {
    pub q: Option<&'a str>,
    pub action: Option<&'a str>,
    pub user: Option<&'a str>,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
}

pub async fn list(
    database: &Database,
    filter: AuditFilter<'_>,
    page: i64,
    page_size: i64,
) -> anyhow::Result<(Vec<AuditLog>, i64)> {
    let page = page.max(1);
    let page_size = page_size.clamp(1, 500);
    let offset = page.saturating_sub(1).saturating_mul(page_size);
    let mut sql = QueryBuilder::<Postgres>::new(
        "SELECT id, user_id, username, role, action, method, path, status, address,
                details::text AS details,
                to_char(created_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at,
                count(*) OVER () AS total_count
           FROM audit_logs
          WHERE TRUE",
    );

    if let Some(q) = filter.q {
        let pattern = format!("%{q}%");
        sql.push(" AND (username ILIKE ")
            .push_bind(pattern.clone())
            .push(" OR path ILIKE ")
            .push_bind(pattern.clone())
            .push(" OR action ILIKE ")
            .push_bind(pattern)
            .push(")");
    }
    if let Some(action) = filter.action {
        sql.push(" AND action = ").push_bind(action.to_string());
    }
    if let Some(user) = filter.user {
        sql.push(" AND lower(username) = lower(")
            .push_bind(user.to_string())
            .push(")");
    }
    if let Some(from) = filter.from {
        sql.push(" AND created_at >= ")
            .push_bind(from.to_string())
            .push("::timestamptz");
    }
    if let Some(to) = filter.to {
        sql.push(" AND created_at <= ")
            .push_bind(to.to_string())
            .push("::timestamptz");
    }
    sql.push(" ORDER BY created_at DESC, id DESC");
    sql.push(" LIMIT ").push_bind(page_size);
    sql.push(" OFFSET ").push_bind(offset);

    let rows = sql
        .build()
        .fetch_all(database.pool())
        .await
        .map_err(|error| anyhow::anyhow!("failed to read the audit log: {error}"))?;

    let mut total = 0_i64;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        total = row.try_get("total_count")?;
        items.push(AuditLog {
            id: row.try_get("id")?,
            user_id: row.try_get("user_id")?,
            username: row.try_get("username")?,
            role: row.try_get("role")?,
            action: row.try_get("action")?,
            method: row.try_get("method")?,
            path: row.try_get("path")?,
            status: row.try_get("status")?,
            address: row.try_get("address")?,
            details: row
                .try_get::<String, _>("details")
                .ok()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or(Value::Null),
            created_at: row.try_get("created_at")?,
        });
    }
    Ok((items, total))
}
