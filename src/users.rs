// The users of the project: passwords, the root user, signup and login, and what a logged-in
// user does with their own row.

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::http::StatusCode;
use deadpool_postgres::Pool;
use tokio_postgres::error::SqlState;

use crate::constant::{PASSWORD_LENGTH_MAX, PASSWORD_LENGTH_MIN, ROOT_USER_ID, ROOT_USER_ROLE, ROOT_USER_USERNAME, TOKEN_CLOCK_TOLERANCE_SEC};
use crate::response::Failure;
use crate::token::{self, Pair};
use crate::AppState;

// A password is stored only as its Argon2 hash, which carries its own salt and settings.
pub fn password_hash(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default().hash_password(password.as_bytes(), &salt).map(|hash| hash.to_string()).map_err(|error| format!("password cannot be hashed: {error}"))
}

// True only when `stored` is a hash of this password.
pub fn password_is(password: &str, stored: &str) -> bool {
    PasswordHash::new(stored).is_ok_and(|hash| Argon2::default().verify_password(password.as_bytes(), &hash).is_ok())
}

// `control.is_root_user_set`: the root user exists and its password is the one of `.env`, which
// always wins. Returns what was done.
pub async fn root_set(pool: &Pool, password: &str) -> Result<&'static str, String> {
    let failed = |error: tokio_postgres::Error| format!("root user cannot be set: {error}");
    let mut client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    let existing = client.query_opt("SELECT password FROM users WHERE id = $1", &[&ROOT_USER_ID]).await.map_err(failed)?;
    match existing {
        Some(row) if password_is(password, row.get(0)) => Ok("unchanged"),
        Some(_) => {
            client.execute("UPDATE users SET password = $1 WHERE id = $2", &[&password_hash(password)?, &ROOT_USER_ID]).await.map_err(failed)?;
            Ok("password set")
        }
        None => {
            // its id is written, not taken from the counter, so the counter is moved past it
            let transaction = client.transaction().await.map_err(failed)?;
            transaction
                .execute("INSERT INTO users (id, username, password, role) OVERRIDING SYSTEM VALUE VALUES ($1, $2, $3, $4)", &[&ROOT_USER_ID, &ROOT_USER_USERNAME, &password_hash(password)?, &ROOT_USER_ROLE])
                .await
                .map_err(failed)?;
            transaction.query("SELECT setval(pg_get_serial_sequence('users', 'id'), (SELECT max(id) FROM users))", &[]).await.map_err(failed)?;
            transaction.commit().await.map_err(failed)?;
            Ok("created")
        }
    }
}

// Hashing is slow on purpose, so it runs beside the requests, never in their way.
async fn hash(password: &str) -> Result<String, Failure> {
    let password = password.to_string();
    match tokio::task::spawn_blocking(move || password_hash(&password)).await {
        Ok(Ok(hash)) => Ok(hash),
        Ok(Err(error)) => Err(internal(error)),
        Err(error) => Err(internal(error)),
    }
}

async fn matches(password: &str, stored: String) -> bool {
    let password = password.to_string();
    tokio::task::spawn_blocking(move || password_is(&password, &stored)).await.unwrap_or(false)
}

fn internal(error: impl std::fmt::Display) -> Failure {
    eprintln!("electron: users: {error}");
    Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
}

// What Postgres refused, in the caller's words: a rule of `schema.json` names itself.
fn refused(error: tokio_postgres::Error) -> Failure {
    match error.as_db_error() {
        Some(database) if database.code() == &SqlState::UNIQUE_VIOLATION => Failure::new(StatusCode::CONFLICT, "username already exists"),
        Some(database) if database.code() == &SqlState::CHECK_VIOLATION => Failure::new(StatusCode::BAD_REQUEST, format!("check failed: {}", database.constraint().unwrap_or("unknown"))),
        _ => internal(error),
    }
}

async fn client(pool: &Pool) -> Result<deadpool_postgres::Object, Failure> {
    pool.get().await.map_err(|error| {
        eprintln!("electron: users: {error}");
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    })
}

fn password_check(password: &str) -> Result<(), Failure> {
    let length = password.chars().count();
    if (PASSWORD_LENGTH_MIN..=PASSWORD_LENGTH_MAX).contains(&length) { Ok(()) } else { Err(Failure::new(StatusCode::BAD_REQUEST, format!("password must be {PASSWORD_LENGTH_MIN} to {PASSWORD_LENGTH_MAX} characters"))) }
}

// A new pair for a user who just proved who they are; that moment is their last activity.
async fn pair_for(app: &AppState, client: &deadpool_postgres::Object, id: i64, role: i16, permissions: &[i32]) -> Result<Pair, Failure> {
    client.execute("UPDATE users SET last_active_at = now() WHERE id = $1", &[&id]).await.map_err(refused)?;
    Ok(token::pair(&app.config.config_token_secret_key, id, role, permissions, token::now_sec()))
}

// `POST /signup`: a new user of a role `config_signup_role` allows, logged in at once.
pub async fn signup(app: &AppState, username: &str, password: &str, role: i64) -> Result<Pair, Failure> {
    let Some(role) = i16::try_from(role).ok().filter(|role| app.signup_role.contains(role)) else {
        return Err(Failure::new(StatusCode::FORBIDDEN, if app.signup_role.is_empty() { "signup is not allowed".to_string() } else { format!("signup is not allowed for role {role}") }));
    };
    password_check(password)?;
    let client = client(&app.pool).await?;
    let row = client.query_one("INSERT INTO users (username, password, role, password_changed_at) VALUES ($1, $2, $3, now()) RETURNING id, permissions", &[&username, &hash(password).await?, &role]).await.map_err(refused)?;
    pair_for(app, &client, row.get(0), role, &row.get::<_, Vec<i32>>(1)).await
}

// `POST /login`. One answer for an unknown user and a wrong password, after the same work, so
// neither the words nor the time say which usernames exist.
pub async fn login(app: &AppState, username: &str, password: &str, role: i64) -> Result<Pair, Failure> {
    const UNKNOWN: &str = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$Dwo4iBWxcqnFt7ksq3rH1Gk1qjBcJm7hFpZ7o0WcZ3E";
    let wrong = || Failure::new(StatusCode::UNAUTHORIZED, "wrong username or password");
    let client = client(&app.pool).await?;
    let row = match i16::try_from(role) {
        Ok(role) => client.query_opt("SELECT id, password, role, permissions, deactivated_at IS NOT NULL FROM users WHERE username = $1 AND role = $2", &[&username, &role]).await.map_err(refused)?,
        Err(_) => None,
    };
    let Some(row) = row else {
        matches(password, UNKNOWN.to_string()).await;
        return Err(wrong());
    };
    if !matches(password, row.get(1)).await {
        return Err(wrong());
    }
    if row.get::<_, bool>(4) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "account deactivated"));
    }
    pair_for(app, &client, row.get(0), row.get(2), &row.get::<_, Vec<i32>>(3)).await
}

// `POST /my/token-refresh`: a refresh token for a new pair, with the user's role and permissions
// as they are now. Refused once the user is deactivated or has changed their password since.
pub async fn token_refresh(app: &AppState, refresh_token: &str) -> Result<Pair, Failure> {
    let claims = token::decode(&app.config.config_token_secret_key, refresh_token, token::Kind::Refresh, token::now_sec()).map_err(|message| Failure::new(StatusCode::UNAUTHORIZED, message))?;
    let client = client(&app.pool).await?;
    let row = client
        .query_opt("SELECT role, permissions, deactivated_at IS NOT NULL, COALESCE(extract(epoch FROM password_changed_at)::bigint, 0) FROM users WHERE id = $1", &[&claims.id])
        .await
        .map_err(refused)?
        .ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?;
    if row.get::<_, bool>(2) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "account deactivated"));
    }
    if u64::try_from(row.get::<_, i64>(3)).unwrap_or(0) > claims.iat + TOKEN_CLOCK_TOLERANCE_SEC {
        return Err(Failure::new(StatusCode::UNAUTHORIZED, "password changed: log in again"));
    }
    pair_for(app, &client, claims.id, row.get(0), &row.get::<_, Vec<i32>>(1)).await
}

// `GET /my/profile`: the user's own row as JSON text, every column except the password.
pub async fn profile(app: &AppState, id: i64) -> Result<Vec<u8>, Failure> {
    let client = client(&app.pool).await?;
    let row = client.query_opt("SELECT (to_jsonb(u) - 'password')::text FROM users u WHERE id = $1", &[&id]).await.map_err(refused)?.ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?;
    Ok(row.get::<_, String>(0).into_bytes())
}

// `PUT /my/profile-update`: the three columns a user owns. A key left out is not changed; null clears it.
pub async fn profile_update(app: &AppState, id: i64, name: Option<Option<&str>>, email: Option<Option<&str>>, mobile: Option<Option<&str>>) -> Result<Vec<u8>, Failure> {
    if name.is_none() && email.is_none() && mobile.is_none() {
        return Err(Failure::new(StatusCode::BAD_REQUEST, "send at least one of name, email, mobile"));
    }
    let client = client(&app.pool).await?;
    client
        .execute(
            "UPDATE users SET name = CASE WHEN $2 THEN $3 ELSE name END, email = CASE WHEN $4 THEN $5 ELSE email END, mobile = CASE WHEN $6 THEN $7 ELSE mobile END, updated_by_id = $1 WHERE id = $1",
            &[&id, &name.is_some(), &name.flatten(), &email.is_some(), &email.flatten(), &mobile.is_some(), &mobile.flatten()],
        )
        .await
        .map_err(refused)?;
    profile(app, id).await
}

// `PUT /my/password-update`: the current password proves it is the owner, not only someone
// holding their token. Every refresh token made before stops working, so it answers a new pair.
pub async fn password_update(app: &AppState, id: i64, password_current: &str, password: &str) -> Result<Pair, Failure> {
    if id == ROOT_USER_ID {
        return Err(Failure::new(StatusCode::FORBIDDEN, "the root user's password is config_root_user_password"));
    }
    password_check(password)?;
    let client = client(&app.pool).await?;
    let stored: String = client.query_opt("SELECT password FROM users WHERE id = $1", &[&id]).await.map_err(refused)?.ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?.get(0);
    if !matches(password_current, stored).await {
        return Err(Failure::new(StatusCode::UNAUTHORIZED, "current password is wrong"));
    }
    let row = client.query_one("UPDATE users SET password = $2, password_changed_at = now(), updated_by_id = $1 WHERE id = $1 RETURNING role, permissions", &[&id, &hash(password).await?]).await.map_err(refused)?;
    pair_for(app, &client, id, row.get(0), &row.get::<_, Vec<i32>>(1)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_matches_only_its_own_hash() {
        let hash = password_hash("password-1").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert_ne!(hash, password_hash("password-1").unwrap());
        assert!(password_is("password-1", &hash));
        assert!(!password_is("password-2", &hash));
        assert!(!password_is("password-1", "password-1"));
    }
}
