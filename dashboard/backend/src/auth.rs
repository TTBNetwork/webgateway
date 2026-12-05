//! Dashboard authentication: TOTP login and per-user JWT.

use std::{
    collections::HashMap,
    env,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, bail};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use shared::database::Database;
use sqlx::Row;
use totp_rs::{Builder, Secret, Totp};
use tracing::{Level, event};

#[derive(Debug, Clone, Serialize)]
pub struct User {
    pub id: String,
    pub username: String,
    pub role: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,
    username: String,
    role: String,
    /// Bumped on logout/admin revoke/role change/TOTP reset. Tokens issued with
    /// an older value are rejected by authenticate().
    #[serde(default)]
    token_version: i64,
    iat: usize,
    exp: usize,
}

/// User row returned by the admin user-management API (never includes secrets).
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct UserSummary {
    pub id: String,
    pub username: String,
    pub role: String,
    pub token_version: i32,
    pub last_login: Option<String>,
    pub last_ip: Option<String>,
    pub created_at: String,
}

pub const USER_ROLES: &[&str] = &["admin", "user", "view"];

pub fn is_valid_role(role: &str) -> bool {
    USER_ROLES.contains(&role)
}

/// Service tokens act as an administrator.
pub fn is_admin(user: &User) -> bool {
    user.role == "admin" || user.role == "service"
}

pub fn can_write_certificates(user: &User) -> bool {
    is_admin(user) || user.role == "user"
}

pub struct LoginSuccess {
    pub token: String,
    pub user: User,
}

/// Result of a login attempt. Unknown users, bad codes and replayed codes all
/// map to Invalid so the API does not disclose which check failed.
pub enum LoginOutcome {
    Success(LoginSuccess),
    Invalid,
    Throttled { retry_after_secs: u64 },
}

/// Create a default admin on an empty users table. The TOTP secret is printed
/// once; an operator must store it in an authenticator app.
pub async fn ensure_default_admin(database: &Database) -> anyhow::Result<()> {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(database.pool())
        .await
        .context("failed to count users")?;
    if count > 0 {
        return Ok(());
    }

    let username = env::var("DASHBOARD_ADMIN_USERNAME").unwrap_or_else(|_| "admin".to_string());
    let totp_secret = match env::var("DASHBOARD_ADMIN_TOTP_SECRET") {
        Ok(secret) if !secret.trim().is_empty() => {
            let secret = secret.trim().to_ascii_uppercase();
            if build_totp(&secret).is_none() {
                bail!("DASHBOARD_ADMIN_TOTP_SECRET is not valid base32");
            }
            secret
        }
        _ => {
            let mut bytes = [0u8; 20];
            getrandom::fill(&mut bytes)
                .map_err(|error| anyhow::anyhow!("randomness failed: {error}"))?;
            Secret::from(bytes).to_base32()
        }
    };
    let jwt_secret = match env::var("DASHBOARD_JWT_SECRET") {
        Ok(secret) if !secret.trim().is_empty() => secret,
        _ => random_hex(32)?,
    };

    let id = random_hex(12)?;
    let sealed_totp = shared::crypto::seal(&totp_secret)?;
    let sealed_jwt = shared::crypto::seal(&jwt_secret)?;
    sqlx::query(
        "INSERT INTO users (id, username, totp_secret, jwt_secret, role, addresses)
         VALUES ($1, $2, $3, $4, 'admin', ARRAY[]::text[])",
    )
    .bind(&id)
    .bind(&username)
    .bind(&sealed_totp)
    .bind(&sealed_jwt)
    .execute(database.pool())
    .await
    .context("failed to create the default admin")?;

    event!(
        Level::WARN,
        username = %username,
        totp_secret = %totp_secret,
        "created default admin; store the TOTP secret and remove it from logs"
    );
    Ok(())
}

/// Verify a bearer JWT and return the current user.
pub async fn authenticate(database: &Database, token: &str) -> Option<User> {
    let claims = unverified_claims(token)?;
    let row = sqlx::query(
        "SELECT id, username, role, jwt_secret, token_version FROM users WHERE id = $1",
    )
    .bind(&claims.sub)
    .fetch_optional(database.pool())
    .await
    .ok()??;

    let stored_jwt_secret: String = row.try_get("jwt_secret").ok()?;
    let jwt_secret = match shared::crypto::open(&stored_jwt_secret) {
        Ok(secret) => secret,
        Err(error) => {
            event!(
                Level::ERROR,
                error = %format!("{error:#}"),
                user = %claims.sub,
                "failed to decrypt the JWT secret"
            );
            return None;
        }
    };
    let validation = Validation::new(Algorithm::HS256);
    let key = DecodingKey::from_secret(jwt_secret.as_bytes()).ok()?;
    let decoded = decode::<Claims>(token, &key, &validation).ok()?;
    let token_version: i32 = row.try_get("token_version").ok()?;
    if decoded.claims.token_version != i64::from(token_version) {
        return None;
    }

    Some(User {
        id: row.try_get("id").ok()?,
        username: row.try_get("username").ok()?,
        role: row.try_get("role").ok()?,
    })
}

/// Validate username + TOTP with replay protection and per-user/IP throttling.
/// The issued JWT expires after `ttl_secs` (configured session lifetime).
pub async fn login(
    database: &Database,
    username: &str,
    code: &str,
    last_ip: Option<String>,
    ttl_secs: u64,
) -> anyhow::Result<LoginOutcome> {
    let keys = login_keys(username, last_ip.as_deref());
    if let Some(retry_after_secs) = LOGIN_LIMITER.locked_for(&keys) {
        return Ok(LoginOutcome::Throttled { retry_after_secs });
    }

    let row = sqlx::query(
        "SELECT id, username, role, totp_secret, jwt_secret, token_version
           FROM users
          WHERE lower(username) = lower($1)",
    )
    .bind(username)
    .fetch_optional(database.pool())
    .await
    .context("failed to load user")?;

    let Some(row) = row else {
        LOGIN_LIMITER.record_failure(&keys);
        return Ok(LoginOutcome::Invalid);
    };

    let id: String = row.try_get("id")?;
    let stored_totp: String = row.try_get("totp_secret")?;
    let mut secrets: Vec<String> =
        vec![shared::crypto::open(&stored_totp).context("failed to decrypt the TOTP secret")?];
    let extra: Vec<String> =
        sqlx::query_scalar("SELECT secret FROM users_client_secrets WHERE user_id = $1")
            .bind(&id)
            .fetch_all(database.pool())
            .await
            .unwrap_or_default();
    for secret in extra {
        secrets
            .push(shared::crypto::open(&secret).context("failed to decrypt a client TOTP secret")?);
    }

    let matched_step = secrets
        .iter()
        .filter_map(|secret| verify_totp_step(secret, code))
        .max();
    let Some(step) = matched_step else {
        LOGIN_LIMITER.record_failure(&keys);
        return Ok(LoginOutcome::Invalid);
    };

    // RFC 6238: a step is accepted at most once. The conditional UPDATE makes
    // the check atomic under concurrent login attempts.
    let updated = sqlx::query(
        "UPDATE users
            SET last_totp_step = $3,
                last_login = now(),
                last_ip = COALESCE($2, last_ip)
          WHERE id = $1
            AND (last_totp_step IS NULL OR last_totp_step < $3)",
    )
    .bind(&id)
    .bind(&last_ip)
    .bind(step as i64)
    .execute(database.pool())
    .await
    .context("failed to update login state")?;
    if updated.rows_affected() == 0 {
        LOGIN_LIMITER.record_failure(&keys);
        event!(
            Level::WARN,
            user = %username,
            step,
            "rejected a replayed TOTP step"
        );
        return Ok(LoginOutcome::Invalid);
    }
    LOGIN_LIMITER.clear(&keys);

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before unix epoch")?
        .as_secs() as usize;
    let expires = usize::try_from(ttl_secs).unwrap_or(usize::MAX);

    let username: String = row.try_get("username")?;
    let role: String = row.try_get("role")?;
    let token_version: i32 = row.try_get("token_version")?;
    let claims = Claims {
        sub: id.clone(),
        username: username.clone(),
        role: role.clone(),
        token_version: i64::from(token_version),
        iat: now,
        exp: now.saturating_add(expires),
    };
    let stored_jwt_secret: String = row.try_get("jwt_secret")?;
    let jwt_secret =
        shared::crypto::open(&stored_jwt_secret).context("failed to decrypt the JWT secret")?;
    let key = EncodingKey::from_secret(jwt_secret.as_bytes())
        .map_err(|error| anyhow::anyhow!("failed to create the JWT key: {error}"))?;
    let token = encode(&Header::default(), &claims, &key).context("failed to sign the JWT")?;

    event!(Level::INFO, user = %username, "dashboard login succeeded");
    Ok(LoginOutcome::Success(LoginSuccess {
        token,
        user: User { id, username, role },
    }))
}

fn unverified_claims(token: &str) -> Option<Claims> {
    let payload = token.split('.').nth(1)?;
    let bytes = data_encoding::BASE64URL_NOPAD
        .decode(payload.as_bytes())
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn verify_totp_step(secret: &str, code: &str) -> Option<u64> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    build_totp(secret).and_then(|totp| totp.check(code.trim(), now))
}

fn build_totp(secret: &str) -> Option<Totp> {
    let secret = Secret::try_from_base32(secret).ok()?;
    Builder::new().with_secret(secret).with_skew(1).build().ok()
}

/// Current TOTP code for the local `mnt` management channel.
pub fn totp_code(secret: &str) -> Option<String> {
    build_totp(secret).map(|totp| totp.generate_current().to_string())
}

pub(crate) fn random_id() -> anyhow::Result<String> {
    random_hex(12)
}

fn random_hex(bytes: usize) -> anyhow::Result<String> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).map_err(|error| anyhow::anyhow!("randomness failed: {error}"))?;
    Ok(data_encoding::HEXLOWER.encode(&buffer))
}

fn new_totp_secret() -> anyhow::Result<String> {
    let mut bytes = [0u8; 20];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("randomness failed: {error}"))?;
    Ok(Secret::from(bytes).to_base32())
}

pub async fn list_users(database: &Database) -> anyhow::Result<Vec<UserSummary>> {
    sqlx::query_as::<_, UserSummary>(
        "SELECT id, username, role, token_version,
                to_char(last_login, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS last_login,
                last_ip,
                to_char(created_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at
           FROM users
          ORDER BY created_at",
    )
    .fetch_all(database.pool())
    .await
    .context("failed to list users")
}

pub async fn get_user(database: &Database, id: &str) -> anyhow::Result<Option<UserSummary>> {
    sqlx::query_as::<_, UserSummary>(
        "SELECT id, username, role, token_version,
                to_char(last_login, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS last_login,
                last_ip,
                to_char(created_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at
           FROM users
          WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(database.pool())
    .await
    .context("failed to load the user")
}

/// Create a user and return the one-time TOTP secret. The secret is never
/// returned again; an admin must hand it to the user immediately.
pub async fn create_user(
    database: &Database,
    username: &str,
    role: &str,
) -> anyhow::Result<(UserSummary, String)> {
    let username = username.trim();
    if username.is_empty() {
        bail!("username is required");
    }
    if !is_valid_role(role) {
        bail!("invalid role: {role}");
    }

    let id = random_hex(12)?;
    let totp_secret = new_totp_secret()?;
    let jwt_secret = random_hex(32)?;
    let sealed_totp = shared::crypto::seal(&totp_secret)?;
    let sealed_jwt = shared::crypto::seal(&jwt_secret)?;
    match sqlx::query(
        "INSERT INTO users (id, username, totp_secret, jwt_secret, role, addresses)
         VALUES ($1, $2, $3, $4, $5, ARRAY[]::text[])",
    )
    .bind(&id)
    .bind(username)
    .bind(&sealed_totp)
    .bind(&sealed_jwt)
    .bind(role)
    .execute(database.pool())
    .await
    {
        Ok(_) => {}
        Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("23505") => {
            bail!("username already exists")
        }
        Err(error) => return Err(error).context("failed to create the user"),
    }

    let summary = get_user(database, &id)
        .await?
        .context("created user disappeared")?;
    Ok((summary, totp_secret))
}

/// Update the username and/or role. A role change bumps token_version so the
/// previous JWT (which carries the old role) stops working immediately.
pub async fn update_user(
    database: &Database,
    id: &str,
    username: Option<&str>,
    role: Option<&str>,
) -> anyhow::Result<Option<UserSummary>> {
    if let Some(username) = username {
        let username = username.trim();
        if username.is_empty() {
            bail!("username is required");
        }
        match sqlx::query("UPDATE users SET username = $2 WHERE id = $1")
            .bind(id)
            .bind(username)
            .execute(database.pool())
            .await
        {
            Ok(_) => {}
            Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("23505") => {
                bail!("username already exists")
            }
            Err(error) => return Err(error).context("failed to update the username"),
        }
    }

    if let Some(role) = role {
        if !is_valid_role(role) {
            bail!("invalid role: {role}");
        }
        sqlx::query(
            "UPDATE users
                SET role = $2, token_version = token_version + 1
              WHERE id = $1",
        )
        .bind(id)
        .bind(role)
        .execute(database.pool())
        .await
        .context("failed to update the role")?;
    }

    get_user(database, id).await
}

pub async fn delete_user(database: &Database, id: &str) -> anyhow::Result<bool> {
    let result = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(id)
        .execute(database.pool())
        .await
        .context("failed to delete the user")?;
    Ok(result.rows_affected() > 0)
}

/// Replace a user's TOTP secret and invalidate existing sessions.
pub async fn reset_totp(database: &Database, id: &str) -> anyhow::Result<Option<String>> {
    let secret = new_totp_secret()?;
    let sealed_secret = shared::crypto::seal(&secret)?;
    let mut tx = database
        .pool()
        .begin()
        .await
        .context("failed to start the TOTP reset transaction")?;
    let result = sqlx::query(
        "UPDATE users
            SET totp_secret = $2, token_version = token_version + 1
          WHERE id = $1",
    )
    .bind(id)
    .bind(&sealed_secret)
    .execute(&mut *tx)
    .await
    .context("failed to reset the TOTP secret")?;
    if result.rows_affected() == 0 {
        tx.rollback()
            .await
            .context("failed to roll back the TOTP reset")?;
        return Ok(None);
    }
    // An administrator reset replaces every TOTP factor for the account, so a
    // stale self-service enrollment must not survive it (A-10 verification:
    // reset returns the user to the unbound state).
    sqlx::query("DELETE FROM users_client_secrets WHERE user_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .context("failed to clear the self-service TOTP secret")?;
    // A half-finished self-service enrollment must not survive the reset
    // either: the candidate secret would otherwise still be confirmable.
    sqlx::query("DELETE FROM users_totp_pending WHERE user_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .context("failed to clear the pending TOTP binding")?;
    tx.commit()
        .await
        .context("failed to commit the TOTP reset")?;
    Ok(Some(secret))
}

/// Enrollment state of the current user's independent TOTP secret.
#[derive(Debug, Clone, Serialize)]
pub struct TotpStatus {
    /// True once a client secret exists in users_client_secrets. The account's
    /// bootstrap secret in users.totp_secret is not counted: binding must
    /// create a separate secret so it can be removed without locking the user
    /// out (mnt/system secrets stay valid).
    pub bound: bool,
    pub enrolled_at: Option<String>,
    pub devices: i64,
}

pub async fn totp_status(database: &Database, user_id: &str) -> anyhow::Result<TotpStatus> {
    let row = sqlx::query(
        "SELECT count(*)::bigint AS devices,
                to_char(min(created_at), 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS enrolled_at
           FROM users_client_secrets
          WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_one(database.pool())
    .await
    .context("failed to read the TOTP enrollment state")?;
    let devices: i64 = row.try_get("devices")?;
    Ok(TotpStatus {
        bound: devices > 0,
        enrolled_at: row.try_get("enrolled_at")?,
        devices,
    })
}

/// Lifetime of a staged (unconfirmed) TOTP binding.
const TOTP_BIND_TTL_MINUTES: i64 = 10;
/// Wrong codes accepted for one pending binding before it is discarded.
pub const TOTP_BIND_MAX_ATTEMPTS: i32 = 5;

/// A staged TOTP binding returned by POST /api/auth/totp/bind. Nothing becomes
/// active until POST /api/auth/totp/confirm verifies a code from the new secret.
#[derive(Debug, Clone, Serialize)]
pub struct TotpBindChallenge {
    pub secret: String,
    pub otpauth_url: String,
    pub expires_at: String,
    pub qr_svg: String,
}

/// Outcome of POST /api/auth/totp/confirm. Every non-bound outcome is a client
/// error with a stable message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TotpConfirmOutcome {
    Bound,
    NoPending,
    Expired,
    InvalidCode,
    TooManyAttempts,
}

impl TotpConfirmOutcome {
    pub fn message(self) -> Option<&'static str> {
        match self {
            Self::Bound => None,
            Self::NoPending => Some("no pending TOTP binding"),
            Self::Expired => Some("binding expired"),
            Self::InvalidCode => Some("invalid TOTP code"),
            Self::TooManyAttempts => Some("too many attempts"),
        }
    }
}

/// Start a two-phase TOTP binding: seal a fresh candidate secret into
/// users_totp_pending (10 minute TTL, zero attempts) and return the enrollment
/// material. users_client_secrets is deliberately untouched, so the current
/// authenticator keeps working until the new one is confirmed.
pub async fn bind_totp(
    database: &Database,
    user_id: &str,
    username: &str,
) -> anyhow::Result<TotpBindChallenge> {
    let secret = new_totp_secret()?;
    let sealed = shared::crypto::seal(&secret)?;
    let otpauth_url = totp_otpauth_url(&secret, username);
    let qr_svg = totp_qr_svg(&otpauth_url)?;

    // One pending binding per user: a new bind replaces the previous candidate
    // (including its attempt counter) instead of accumulating stale secrets.
    let row = sqlx::query(
        "INSERT INTO users_totp_pending (user_id, secret, attempts, created_at, expires_at)
         VALUES ($1, $2, 0, now(), now() + make_interval(mins => $3))
         ON CONFLICT (user_id) DO UPDATE
            SET secret = EXCLUDED.secret,
                attempts = 0,
                created_at = now(),
                expires_at = EXCLUDED.expires_at
         RETURNING to_char(expires_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at",
    )
    .bind(user_id)
    .bind(&sealed)
    .bind(TOTP_BIND_TTL_MINUTES as i32)
    .fetch_one(database.pool())
    .await
    .context("failed to stage the TOTP binding")?;

    Ok(TotpBindChallenge {
        secret,
        otpauth_url,
        expires_at: row.try_get("expires_at")?,
        qr_svg,
    })
}

/// Finish a two-phase TOTP binding. On success the previous client secret is
/// replaced by the pending one and the pending row is removed, all in one
/// transaction. Failed codes increment the pending attempt counter; reaching
/// TOTP_BIND_MAX_ATTEMPTS discards the pending binding.
pub async fn confirm_totp(
    database: &Database,
    user_id: &str,
    code: &str,
) -> anyhow::Result<TotpConfirmOutcome> {
    let mut tx = database
        .pool()
        .begin()
        .await
        .context("failed to start the TOTP confirmation transaction")?;

    // FOR UPDATE serializes concurrent confirmations for the same user so the
    // attempt counter cannot be bypassed by parallel requests.
    let row = sqlx::query(
        "SELECT secret, attempts, expires_at <= now() AS expired
           FROM users_totp_pending
          WHERE user_id = $1
          FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .context("failed to load the pending TOTP binding")?;

    let Some(row) = row else {
        tx.rollback()
            .await
            .context("failed to roll back the TOTP confirmation")?;
        return Ok(TotpConfirmOutcome::NoPending);
    };

    let sealed: String = row.try_get("secret")?;
    let attempts: i32 = row.try_get("attempts")?;
    let expired: bool = row.try_get("expired")?;

    if expired || attempts >= TOTP_BIND_MAX_ATTEMPTS {
        delete_pending_totp(&mut tx, user_id).await?;
        tx.commit()
            .await
            .context("failed to commit the TOTP confirmation cleanup")?;
        return Ok(if expired {
            TotpConfirmOutcome::Expired
        } else {
            TotpConfirmOutcome::TooManyAttempts
        });
    }

    let secret =
        shared::crypto::open(&sealed).context("failed to decrypt the pending TOTP secret")?;
    let Some(step) = verify_totp_step(&secret, code) else {
        let attempts: i32 = sqlx::query_scalar(
            "UPDATE users_totp_pending
                SET attempts = attempts + 1
              WHERE user_id = $1
              RETURNING attempts",
        )
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .context("failed to record a failed TOTP confirmation")?;
        if attempts >= TOTP_BIND_MAX_ATTEMPTS {
            delete_pending_totp(&mut tx, user_id).await?;
            tx.commit()
                .await
                .context("failed to commit the TOTP confirmation cleanup")?;
            return Ok(TotpConfirmOutcome::TooManyAttempts);
        }
        tx.commit()
            .await
            .context("failed to commit the failed TOTP confirmation")?;
        return Ok(TotpConfirmOutcome::InvalidCode);
    };

    // Consume the confirmed step so the same code cannot immediately be used
    // again for a login. Later steps remain valid.
    sqlx::query(
        "UPDATE users
            SET last_totp_step = GREATEST(COALESCE(last_totp_step, 0), $2)
          WHERE id = $1",
    )
    .bind(user_id)
    .bind(step as i64)
    .execute(&mut *tx)
    .await
    .context("failed to mark the confirmed TOTP step as used")?;

    // One bound device at a time: the verified candidate replaces the previous
    // client secret. users.totp_secret (bootstrap/mnt) is never touched.
    sqlx::query("DELETE FROM users_client_secrets WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .context("failed to clear the previous TOTP secret")?;
    let sealed = shared::crypto::seal(&secret)?;
    sqlx::query("INSERT INTO users_client_secrets (user_id, secret) VALUES ($1, $2)")
        .bind(user_id)
        .bind(&sealed)
        .execute(&mut *tx)
        .await
        .context("failed to store the confirmed TOTP secret")?;
    delete_pending_totp(&mut tx, user_id).await?;
    tx.commit()
        .await
        .context("failed to commit the TOTP confirmation")?;
    event!(Level::INFO, user = %user_id, "dashboard TOTP binding confirmed");
    Ok(TotpConfirmOutcome::Bound)
}

async fn delete_pending_totp(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: &str,
) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM users_totp_pending WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut **tx)
        .await
        .context("failed to remove the pending TOTP binding")?;
    Ok(())
}

/// Render the otpauth URI as an SVG QR code (~220 px, dark modules on white
/// with a quiet zone). The qrcode crate escapes all emitted markup.
fn totp_qr_svg(otpauth_url: &str) -> anyhow::Result<String> {
    use qrcode::{QrCode, render::svg};

    let code = QrCode::new(otpauth_url.as_bytes()).map_err(|error| {
        anyhow::anyhow!("failed to encode the otpauth URI as a QR code: {error}")
    })?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(svg::Color("#111827"))
        .light_color(svg::Color("#ffffff"))
        .quiet_zone(true)
        .build())
}

/// Remove the independent client TOTP secret. The bootstrap secret in
/// users.totp_secret remains valid, so the user is never locked out. An
/// unconfirmed binding is discarded at the same time.
pub async fn unbind_totp(database: &Database, user_id: &str) -> anyhow::Result<bool> {
    let mut tx = database
        .pool()
        .begin()
        .await
        .context("failed to start the TOTP unbind transaction")?;
    let result = sqlx::query("DELETE FROM users_client_secrets WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .context("failed to remove the TOTP secret")?;
    delete_pending_totp(&mut tx, user_id).await?;
    tx.commit()
        .await
        .context("failed to commit the TOTP unbind")?;
    Ok(result.rows_affected() > 0)
}

fn totp_otpauth_url(secret: &str, username: &str) -> String {
    let label = percent_encode(&format!("WebGateway:{username}"));
    let issuer = percent_encode("WebGateway");
    format!(
        "otpauth://totp/{label}?secret={secret}&issuer={issuer}&algorithm=SHA1&digits=6&period=30"
    )
}

/// Minimal RFC 3986 percent-encoding for the otpauth URI (the secret is
/// base32 and needs no encoding).
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub async fn revoke_tokens(database: &Database, id: &str) -> anyhow::Result<bool> {
    let result = sqlx::query("UPDATE users SET token_version = token_version + 1 WHERE id = $1")
        .bind(id)
        .execute(database.pool())
        .await
        .context("failed to revoke the user tokens")?;
    Ok(result.rows_affected() > 0)
}

pub async fn count_admins(database: &Database) -> anyhow::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM users WHERE role = 'admin'")
        .fetch_one(database.pool())
        .await
        .context("failed to count admins")
}

const LOGIN_MAX_FAILURES: u32 = 5;
const LOGIN_WINDOW: Duration = Duration::from_secs(300);
const LOGIN_LOCK: Duration = Duration::from_secs(300);
const LOGIN_MAX_ENTRIES: usize = 4096;

#[derive(Debug, Clone, Copy)]
struct LimiterPolicy {
    max_failures: u32,
    window: Duration,
    lock: Duration,
}

impl Default for LimiterPolicy {
    fn default() -> Self {
        Self {
            max_failures: LOGIN_MAX_FAILURES,
            window: LOGIN_WINDOW,
            lock: LOGIN_LOCK,
        }
    }
}

struct Attempt {
    failures: u32,
    window_started: Instant,
    locked_until: Option<Instant>,
}

struct LoginLimiter {
    policy: LimiterPolicy,
    entries: Mutex<HashMap<String, Attempt>>,
}

impl LoginLimiter {
    fn new(policy: LimiterPolicy) -> Self {
        Self {
            policy,
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn locked_for(&self, keys: &[String]) -> Option<u64> {
        let now = Instant::now();
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        keys.iter()
            .filter_map(|key| entries.get(key))
            .filter_map(|attempt| attempt.locked_until)
            .filter(|until| *until > now)
            .map(|until| until.duration_since(now).as_secs().max(1))
            .max()
    }

    fn record_failure(&self, keys: &[String]) {
        let now = Instant::now();
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        if entries.len() >= LOGIN_MAX_ENTRIES {
            entries.retain(|_, attempt| {
                attempt.locked_until.is_some_and(|until| until > now)
                    || now.duration_since(attempt.window_started) <= self.policy.window
            });
        }

        for key in keys {
            let attempt = entries.entry(key.clone()).or_insert_with(|| Attempt {
                failures: 0,
                window_started: now,
                locked_until: None,
            });
            if now.duration_since(attempt.window_started) > self.policy.window {
                attempt.failures = 0;
                attempt.window_started = now;
                attempt.locked_until = None;
            }
            attempt.failures = attempt.failures.saturating_add(1);
            if attempt.failures >= self.policy.max_failures {
                attempt.locked_until = Some(now + self.policy.lock);
            }
        }
    }

    fn clear(&self, keys: &[String]) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for key in keys {
            entries.remove(key);
        }
    }
}

static LOGIN_LIMITER: LazyLock<LoginLimiter> =
    LazyLock::new(|| LoginLimiter::new(LimiterPolicy::default()));

fn login_keys(username: &str, last_ip: Option<&str>) -> Vec<String> {
    let mut keys = vec![format!("user:{}", username.trim().to_ascii_lowercase())];
    if let Some(ip) = last_ip {
        keys.push(format!("ip:{}", ip.trim()));
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totp_round_trip() {
        let secret = Secret::from([7u8; 20]);
        let totp = Builder::new()
            .with_secret(secret)
            .with_skew(1)
            .build()
            .unwrap();
        let code = totp.generate(1_700_000_000).to_string();
        assert!(totp.check(&code, 1_700_000_000).is_some());
    }

    #[test]
    fn rejects_invalid_totp_secret() {
        assert!(build_totp("not-base32").is_none());
    }

    #[test]
    fn login_limiter_locks_and_clears() {
        let limiter = LoginLimiter::new(LimiterPolicy {
            max_failures: 2,
            window: Duration::from_secs(60),
            lock: Duration::from_secs(60),
        });
        let keys = vec!["user:alice".to_string()];
        assert!(limiter.locked_for(&keys).is_none());
        limiter.record_failure(&keys);
        assert!(limiter.locked_for(&keys).is_none());
        limiter.record_failure(&keys);
        assert!(limiter.locked_for(&keys).is_some());
        limiter.clear(&keys);
        assert!(limiter.locked_for(&keys).is_none());
    }

    #[test]
    fn verifies_and_reports_the_totp_step() {
        let bytes = [7u8; 20];
        let secret = Secret::from(bytes).to_base32();
        let totp = Builder::new()
            .with_secret(Secret::from(bytes))
            .with_skew(1)
            .build()
            .unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let code = totp.generate(now).to_string();
        assert_eq!(verify_totp_step(&secret, &code), Some(now / 30));
        assert!(verify_totp_step(&secret, "not-a-code").is_none());
    }

    #[test]
    fn builds_an_otpauth_uri_for_binding() {
        let url = totp_otpauth_url("JBSWY3DPEHPK3PXP", "ops+admin@example.com");
        assert!(url.starts_with("otpauth://totp/WebGateway%3Aops%2Badmin%40example.com?"));
        assert!(url.contains("secret=JBSWY3DPEHPK3PXP"));
        assert!(url.contains("issuer=WebGateway"));
        assert!(url.contains("digits=6"));
    }

    #[test]
    fn confirm_outcomes_map_to_stable_client_messages() {
        assert_eq!(TotpConfirmOutcome::Bound.message(), None);
        assert_eq!(
            TotpConfirmOutcome::NoPending.message(),
            Some("no pending TOTP binding")
        );
        assert_eq!(
            TotpConfirmOutcome::Expired.message(),
            Some("binding expired")
        );
        assert_eq!(
            TotpConfirmOutcome::InvalidCode.message(),
            Some("invalid TOTP code")
        );
        assert_eq!(
            TotpConfirmOutcome::TooManyAttempts.message(),
            Some("too many attempts")
        );
        assert_eq!(TOTP_BIND_MAX_ATTEMPTS, 5);
    }

    #[test]
    fn renders_a_svg_qr_code_for_the_otpauth_uri() {
        let url = totp_otpauth_url("JBSWY3DPEHPK3PXP", "ops+admin@example.com");
        let svg = totp_qr_svg(&url).unwrap();
        assert!(svg.starts_with("<?xml"));
        assert!(svg.contains("<svg"));
        assert!(svg.contains("xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.contains("fill=\"#111827\""));
        assert!(svg.contains("fill=\"#ffffff\""));
        assert!(svg.contains("<path"));
        let width: u32 = svg
            .split("width=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .and_then(|value| value.parse().ok())
            .unwrap();
        assert!((220..=260).contains(&width), "unexpected QR width {width}");
        // The URI text is encoded as modules, never embedded as markup.
        assert!(!svg.contains("otpauth://"));
    }

    #[test]
    fn percent_encodes_non_unreserved_bytes() {
        assert_eq!(percent_encode("a b/c"), "a%20b%2Fc");
        assert_eq!(percent_encode("A-Z_0.9~"), "A-Z_0.9~");
    }

    #[test]
    fn validates_roles_and_permissions() {
        for role in ["admin", "user", "view"] {
            assert!(is_valid_role(role));
        }
        assert!(!is_valid_role("root"));

        let admin = User {
            id: "1".into(),
            username: "admin".into(),
            role: "admin".into(),
        };
        let user = User {
            id: "2".into(),
            username: "user".into(),
            role: "user".into(),
        };
        let view = User {
            id: "3".into(),
            username: "view".into(),
            role: "view".into(),
        };
        let service = User {
            id: "service".into(),
            username: "service".into(),
            role: "service".into(),
        };

        assert!(is_admin(&admin));
        assert!(is_admin(&service));
        assert!(!is_admin(&user));
        assert!(can_write_certificates(&admin));
        assert!(can_write_certificates(&user));
        assert!(!can_write_certificates(&view));
    }
}
