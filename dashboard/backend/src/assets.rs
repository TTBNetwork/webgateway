//! Per-site static assets and custom error-page content (E-01).
//!
//! Assets are stored in PostgreSQL and only written through the dashboard API.
//! The API enforces a 16 MiB per-site quota in a transaction; the gateway keeps
//! a read-only in-memory copy loaded during configuration sync.

use axum::body::Bytes;
use data_encoding::HEXLOWER;
use serde::Serialize;
use sha2::{Digest, Sha256};
use shared::database::Database;
use sqlx::Row;

pub const ASSET_QUOTA_BYTES: i64 = 16 * 1024 * 1024;
pub const MAX_ASSET_BYTES: usize = 16 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 512;
const MAX_CONTENT_TYPE_BYTES: usize = 128;

#[derive(Debug)]
pub enum AssetError {
    NotFound,
    Invalid(String),
    TooLarge,
    Quota,
    Conflict(String),
    Database(sqlx::Error),
}

impl From<sqlx::Error> for AssetError {
    fn from(value: sqlx::Error) -> Self {
        Self::Database(value)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AssetMeta {
    pub path: String,
    pub content_type: String,
    pub etag: String,
    pub size: i64,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
pub struct AssetList {
    pub items: Vec<AssetMeta>,
    pub usage: i64,
    pub quota: i64,
}

#[derive(Debug)]
pub struct AssetContent {
    pub content: Bytes,
    pub content_type: String,
    pub etag: String,
}

/// Normalize an API/asset path to a canonical absolute path.
pub fn normalize_path(raw: &str) -> Result<String, AssetError> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(AssetError::Invalid("asset path is empty".to_string()));
    }
    if value.contains('\\') || value.contains('\0') {
        return Err(AssetError::Invalid(
            "asset path must not contain backslashes or NUL bytes".to_string(),
        ));
    }

    let mut segments = Vec::new();
    for segment in value.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(AssetError::Invalid(
                "asset path must not contain '..'".to_string(),
            ));
        }
        if segment.chars().any(char::is_control) {
            return Err(AssetError::Invalid(
                "asset path must not contain control characters".to_string(),
            ));
        }
        segments.push(segment);
    }
    if segments.is_empty() {
        return Err(AssetError::Invalid(
            "asset path must name a file".to_string(),
        ));
    }

    let path = format!("/{}", segments.join("/"));
    if path.len() > MAX_PATH_BYTES {
        return Err(AssetError::Invalid("asset path is too long".to_string()));
    }
    Ok(path)
}

/// Infer a content type from the extension when the caller did not provide one.
pub fn content_type_for(path: &str, provided: Option<&str>) -> Result<String, AssetError> {
    if let Some(value) = provided.map(str::trim).filter(|value| !value.is_empty()) {
        if value.contains('\r') || value.contains('\n') || value.len() > MAX_CONTENT_TYPE_BYTES {
            return Err(AssetError::Invalid("invalid content type".to_string()));
        }
        return Ok(value.to_string());
    }

    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    let inferred = match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "xml" => "application/xml; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "map" => "application/json",
        "wasm" => "application/wasm",
        "avif" => "image/avif",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "csv" => "text/csv; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    };
    Ok(inferred.to_string())
}

pub async fn list(database: &Database, website_id: &str) -> Result<AssetList, AssetError> {
    let rows = sqlx::query(
        "SELECT path, content_type, etag, size,
                to_char(updated_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS updated_at
           FROM website_assets
          WHERE website_id = $1
          ORDER BY path",
    )
    .bind(website_id)
    .fetch_all(database.pool())
    .await?;

    let mut items = Vec::with_capacity(rows.len());
    let mut usage = 0_i64;
    for row in rows {
        let size: i64 = row.try_get("size")?;
        usage = usage.saturating_add(size);
        items.push(AssetMeta {
            path: row.try_get("path")?,
            content_type: row.try_get("content_type")?,
            etag: row.try_get("etag")?,
            size,
            updated_at: row.try_get("updated_at")?,
        });
    }
    Ok(AssetList {
        items,
        usage,
        quota: ASSET_QUOTA_BYTES,
    })
}

pub async fn get(
    database: &Database,
    website_id: &str,
    path: &str,
) -> Result<Option<AssetContent>, AssetError> {
    let path = normalize_path(path)?;
    let row = sqlx::query(
        "SELECT content, content_type, etag
           FROM website_assets
          WHERE website_id = $1 AND path = $2",
    )
    .bind(website_id)
    .bind(&path)
    .fetch_optional(database.pool())
    .await?;
    row.map(|row| {
        Ok::<_, AssetError>(AssetContent {
            content: Bytes::from(row.try_get::<Vec<u8>, _>("content")?),
            content_type: row.try_get("content_type")?,
            etag: row.try_get("etag")?,
        })
    })
    .transpose()
}

/// Conditional semantics for an asset write. Empty options keep the legacy
/// unconditional upsert used by directory uploads.
#[derive(Debug, Default, Clone)]
pub struct WritePolicy {
    /// Require the stored ETag to match (optimistic concurrency).
    pub if_match: Option<String>,
    /// Refuse to overwrite an existing asset (used by the upload dialog).
    pub if_none_match: bool,
}

pub async fn put_checked(
    database: &Database,
    website_id: &str,
    path: &str,
    content: Bytes,
    provided_content_type: Option<&str>,
    policy: &WritePolicy,
) -> Result<AssetMeta, AssetError> {
    let path = normalize_path(path)?;
    let content_type = content_type_for(&path, provided_content_type)?;
    if content.len() > MAX_ASSET_BYTES {
        return Err(AssetError::TooLarge);
    }
    let size = content.len() as i64;
    let etag = HEXLOWER.encode(&Sha256::digest(&content));

    let mut tx = database.pool().begin().await?;
    let exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM websites WHERE id = $1 FOR UPDATE")
            .bind(website_id)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        return Err(AssetError::NotFound);
    }

    let previous =
        sqlx::query("SELECT size, etag FROM website_assets WHERE website_id = $1 AND path = $2")
            .bind(website_id)
            .bind(&path)
            .fetch_optional(&mut *tx)
            .await?;
    let previous_size = match &previous {
        Some(row) => Some(row.try_get::<i64, _>("size")?),
        None => None,
    };
    let previous_etag = match &previous {
        Some(row) => Some(row.try_get::<String, _>("etag")?),
        None => None,
    };
    if policy.if_none_match && previous.is_some() {
        return Err(AssetError::Conflict(
            "an asset already exists at this path".to_string(),
        ));
    }
    if let Some(expected) = &policy.if_match {
        match &previous_etag {
            Some(current) if current == expected => {}
            Some(_) => {
                return Err(AssetError::Conflict(
                    "the asset changed since it was read".to_string(),
                ));
            }
            None => {
                return Err(AssetError::Conflict(
                    "the asset no longer exists".to_string(),
                ));
            }
        }
    }
    let usage: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size), 0)::bigint FROM website_assets WHERE website_id = $1",
    )
    .bind(website_id)
    .fetch_one(&mut *tx)
    .await?;
    let next_usage = usage
        .saturating_sub(previous_size.unwrap_or(0))
        .saturating_add(size);
    if next_usage > ASSET_QUOTA_BYTES {
        return Err(AssetError::Quota);
    }

    let updated_at: String = sqlx::query_scalar(
        "INSERT INTO website_assets
             (website_id, path, content, content_type, etag, size)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (website_id, path) DO UPDATE SET
             content = EXCLUDED.content,
             content_type = EXCLUDED.content_type,
             etag = EXCLUDED.etag,
             size = EXCLUDED.size,
             updated_at = now()
         RETURNING to_char(updated_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .bind(website_id)
    .bind(&path)
    .bind(content.as_ref())
    .bind(&content_type)
    .bind(&etag)
    .bind(size)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE websites SET updated_at = now() WHERE id = $1")
        .bind(website_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    Ok(AssetMeta {
        path,
        content_type,
        etag,
        size,
        updated_at,
    })
}

pub async fn delete(database: &Database, website_id: &str, path: &str) -> Result<bool, AssetError> {
    let path = normalize_path(path)?;
    let mut tx = database.pool().begin().await?;
    let exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM websites WHERE id = $1 FOR UPDATE")
            .bind(website_id)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        return Err(AssetError::NotFound);
    }
    let deleted = sqlx::query("DELETE FROM website_assets WHERE website_id = $1 AND path = $2")
        .bind(website_id)
        .bind(&path)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if deleted > 0 {
        sqlx::query("UPDATE websites SET updated_at = now() WHERE id = $1")
            .bind(website_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(deleted > 0)
}

/// Copy an asset to a new path inside the same site. The destination must not
/// exist yet; the quota check mirrors uploads.
pub async fn copy(
    database: &Database,
    website_id: &str,
    from: &str,
    to: &str,
) -> Result<AssetMeta, AssetError> {
    let from = normalize_path(from)?;
    let to = normalize_path(to)?;
    if from == to {
        return Err(AssetError::Invalid(
            "source and destination are identical".to_string(),
        ));
    }
    let mut tx = database.pool().begin().await?;
    let exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM websites WHERE id = $1 FOR UPDATE")
            .bind(website_id)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        return Err(AssetError::NotFound);
    }
    let row = sqlx::query(
        "SELECT content, content_type, etag, size
           FROM website_assets
          WHERE website_id = $1 AND path = $2",
    )
    .bind(website_id)
    .bind(&from)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(AssetError::NotFound);
    };
    let content: Vec<u8> = row.try_get("content")?;
    let source_content_type: String = row.try_get("content_type")?;
    let etag: String = row.try_get("etag")?;
    let size: i64 = row.try_get("size")?;

    let destination_taken: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM website_assets WHERE website_id = $1 AND path = $2")
            .bind(website_id)
            .bind(&to)
            .fetch_optional(&mut *tx)
            .await?;
    if destination_taken.is_some() {
        return Err(AssetError::Conflict(
            "an asset already exists at the destination".to_string(),
        ));
    }
    let usage: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size), 0)::bigint FROM website_assets WHERE website_id = $1",
    )
    .bind(website_id)
    .fetch_one(&mut *tx)
    .await?;
    if usage.saturating_add(size) > ASSET_QUOTA_BYTES {
        return Err(AssetError::Quota);
    }

    let provided = if source_content_type == "application/octet-stream" {
        None
    } else {
        Some(source_content_type.as_str())
    };
    let content_type = content_type_for(&to, provided)?;
    let updated_at: String = sqlx::query_scalar(
        "INSERT INTO website_assets
             (website_id, path, content, content_type, etag, size)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING to_char(updated_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .bind(website_id)
    .bind(&to)
    .bind(&content)
    .bind(&content_type)
    .bind(&etag)
    .bind(size)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE websites SET updated_at = now() WHERE id = $1")
        .bind(website_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(AssetMeta {
        path: to,
        content_type,
        etag,
        size,
        updated_at,
    })
}

/// Rename or move an asset. Folder moves are driven by the caller iterating
/// the matching paths; the storage model is flat.
pub async fn move_asset(
    database: &Database,
    website_id: &str,
    from: &str,
    to: &str,
) -> Result<AssetMeta, AssetError> {
    let from = normalize_path(from)?;
    let to = normalize_path(to)?;
    if from == to {
        return Err(AssetError::Invalid(
            "source and destination are identical".to_string(),
        ));
    }
    let mut tx = database.pool().begin().await?;
    let exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM websites WHERE id = $1 FOR UPDATE")
            .bind(website_id)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        return Err(AssetError::NotFound);
    }
    let source =
        sqlx::query("SELECT etag, size FROM website_assets WHERE website_id = $1 AND path = $2")
            .bind(website_id)
            .bind(&from)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(source) = source else {
        return Err(AssetError::NotFound);
    };
    let etag: String = source.try_get("etag")?;
    let size: i64 = source.try_get("size")?;
    let destination_taken: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM website_assets WHERE website_id = $1 AND path = $2")
            .bind(website_id)
            .bind(&to)
            .fetch_optional(&mut *tx)
            .await?;
    if destination_taken.is_some() {
        return Err(AssetError::Conflict(
            "an asset already exists at the destination".to_string(),
        ));
    }
    let content_type = content_type_for(&to, None)?;
    let updated_at: String = sqlx::query_scalar(
        "UPDATE website_assets
            SET path = $3, content_type = $4, updated_at = now()
          WHERE website_id = $1 AND path = $2
          RETURNING to_char(updated_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .bind(website_id)
    .bind(&from)
    .bind(&to)
    .bind(&content_type)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE websites SET updated_at = now() WHERE id = $1")
        .bind(website_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(AssetMeta {
        path: to,
        content_type,
        etag,
        size,
        updated_at,
    })
}

/// Delete several assets in one transaction (batch selection in the console).
pub async fn delete_many(
    database: &Database,
    website_id: &str,
    paths: &[String],
) -> Result<usize, AssetError> {
    if paths.is_empty() {
        return Ok(0);
    }
    let mut normalized = Vec::with_capacity(paths.len());
    for path in paths {
        normalized.push(normalize_path(path)?);
    }
    let mut tx = database.pool().begin().await?;
    let exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM websites WHERE id = $1 FOR UPDATE")
            .bind(website_id)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        return Err(AssetError::NotFound);
    }
    let deleted =
        sqlx::query("DELETE FROM website_assets WHERE website_id = $1 AND path = ANY($2)")
            .bind(website_id)
            .bind(&normalized)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    if deleted > 0 {
        sqlx::query("UPDATE websites SET updated_at = now() WHERE id = $1")
            .bind(website_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(deleted as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_absolute_paths() {
        assert_eq!(normalize_path("404.html").unwrap(), "/404.html");
        assert_eq!(normalize_path("/.wg//404.html").unwrap(), "/.wg/404.html");
        assert_eq!(normalize_path("/a/./b").unwrap(), "/a/b");
    }

    #[test]
    fn rejects_traversal_and_empty_paths() {
        assert!(normalize_path("").is_err());
        assert!(normalize_path("/").is_err());
        assert!(normalize_path("/a/../b").is_err());
        assert!(normalize_path("/a\\b").is_err());
        assert!(normalize_path("/a\0b").is_err());
    }

    #[test]
    fn infers_content_types() {
        assert_eq!(
            content_type_for("/404.html", None).unwrap(),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            content_type_for("/app.js", None).unwrap(),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            content_type_for("/x.bin", Some("application/octet-stream")).unwrap(),
            "application/octet-stream"
        );
        assert_eq!(
            content_type_for("/sitemap.xml", None).unwrap(),
            "application/xml; charset=utf-8"
        );
        assert_eq!(
            content_type_for("/site.webmanifest", None).unwrap(),
            "application/manifest+json"
        );
        assert_eq!(
            content_type_for("/assets/app.wasm", None).unwrap(),
            "application/wasm"
        );
    }
}
