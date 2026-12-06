// The users of the project: passwords, the root user, signup and login, and what a logged-in
// user does with their own row.

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use axum::http::StatusCode;
use deadpool_postgres::Pool;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::Type;

use crate::constant::{USERS_TOKEN_COLUMN, PASSWORD_HASH_CONCURRENT_MAX, PASSWORD_HASH_ITERATIONS, PASSWORD_HASH_MEMORY_KB, PASSWORD_HASH_PARALLELISM, PASSWORD_LENGTH_MAX, PASSWORD_LENGTH_MIN, ROOT_USER_ID, ROOT_USER_ROLE, ROOT_USER_USERNAME, USERS_LAST_ACTIVE_SEC};
use crate::router::middleware::User;
use crate::router::response::Failure;
use crate::function::token::{self, Pair};
use crate::AppState;

fn hasher() -> Argon2<'static> {
    let params = Params::new(PASSWORD_HASH_MEMORY_KB, PASSWORD_HASH_ITERATIONS, PASSWORD_HASH_PARALLELISM, None).expect("the password hash constants are valid");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

// A hash of nothing anyone knows, made once with today's constants: a login for an unknown user
// is checked against it, so it takes as long as one for a real user.
static UNKNOWN: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| password_hash("unknown").unwrap_or_default());

// Made at startup, so the first login does not pay for it.
pub fn prepare() {
    std::sync::LazyLock::force(&UNKNOWN);
}

// A password is stored only as its Argon2 hash, which carries its own salt and settings.
pub fn password_hash(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    hasher().hash_password(password.as_bytes(), &salt).map(|hash| hash.to_string()).map_err(|error| format!("password cannot be hashed: {error}"))
}

// True only when `stored` is a hash of this password.
pub fn password_is(password: &str, stored: &str) -> bool {
    PasswordHash::new(stored).is_ok_and(|hash| hasher().verify_password(password.as_bytes(), &hash).is_ok())
}

// `control.is_root_user_set`: at every start the root user exists, its password is the one of
// `.env` (which always wins), and it holds the permission of every route that asks for one, as
// `api.json` lists them now. It is then a user like any other: every check applies to it.
// Returns what was done.
pub async fn root_set(pool: &Pool, password: &str, permissions: &[i32]) -> Result<String, String> {
    let failed = |error: tokio_postgres::Error| format!("root user cannot be set: {}", crate::postgres::described(&error));
    let mut client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    const READ: &str = "SELECT password, permissions FROM users WHERE id = $1";
    let row = match client.query_opt(READ, &[&ROOT_USER_ID]).await.map_err(failed)? {
        Some(row) => row,
        None => {
            // its id is written, not taken from the counter, so the counter is moved past it. Two
            // servers that start on a new database at once both find no root user: the one that
            // writes second finds the row there and goes on with it, as a later start would
            let transaction = client.transaction().await.map_err(failed)?;
            let created = transaction
                .execute("INSERT INTO users (id, username, password, role, permissions) OVERRIDING SYSTEM VALUE VALUES ($1, $2, $3, $4, $5) ON CONFLICT (id) DO NOTHING", &[&ROOT_USER_ID, &ROOT_USER_USERNAME, &password_hash(password)?, &ROOT_USER_ROLE, &permissions])
                .await
                .map_err(failed)?;
            if created == 1 {
                transaction.query("SELECT setval(pg_get_serial_sequence('users', 'id'), (SELECT max(id) FROM users))", &[]).await.map_err(failed)?;
                transaction.commit().await.map_err(failed)?;
                return Ok("created".to_string());
            }
            drop(transaction);
            client.query_one(READ, &[&ROOT_USER_ID]).await.map_err(failed)?
        }
    };
    let mut done = Vec::new();
    if !password_is(password, row.get(0)) {
        client.execute("UPDATE users SET password = $1 WHERE id = $2", &[&password_hash(password)?, &ROOT_USER_ID]).await.map_err(failed)?;
        done.push("password set");
    }
    if row.get::<_, Vec<i32>>(1) != permissions {
        client.execute("UPDATE users SET permissions = $1 WHERE id = $2", &[&permissions, &ROOT_USER_ID]).await.map_err(failed)?;
        done.push("permissions set");
    }
    Ok(if done.is_empty() { "unchanged".to_string() } else { done.join(", ") })
}

// Hashing is slow and memory-hungry on purpose. It runs beside the requests, never in their way,
// and only so many at once: without that limit a burst of logins could take all the memory.
static HASHING: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(PASSWORD_HASH_CONCURRENT_MAX)));

async fn hash(password: &str) -> Result<String, Failure> {
    let password = password.to_string();
    // the turn goes with the work: a caller that leaves does not free it while the hash still runs
    let turn = HASHING.clone().acquire_owned().await.map_err(internal)?;
    match tokio::task::spawn_blocking(move || { let _turn = turn; password_hash(&password) }).await {
        Ok(Ok(hash)) => Ok(hash),
        Ok(Err(error)) => Err(internal(error)),
        Err(error) => Err(internal(error)),
    }
}

async fn matches(password: &str, stored: String) -> bool {
    let password = password.to_string();
    let Ok(turn) = HASHING.clone().acquire_owned().await else { return false };
    tokio::task::spawn_blocking(move || { let _turn = turn; password_is(&password, &stored) }).await.unwrap_or(false)
}

fn internal(error: impl std::fmt::Display) -> Failure {
    eprintln!("electron: users: {error}");
    Failure::internal()
}

// What Postgres refused, as every route answers it (`response::refused`). The one rule said in
// other words is the table's own: a login name already taken in its role.
fn refused(error: tokio_postgres::Error) -> Failure {
    static USERNAME_RULE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| crate::postgres::schema::unique_name(crate::postgres::schema::TABLE_USERS, &USERNAME_UNIQUE.map(str::to_string), None));
    match error.as_db_error() {
        Some(database) if database.code() == &SqlState::UNIQUE_VIOLATION && database.constraint() == Some(USERNAME_RULE.as_str()) => Failure::new(StatusCode::CONFLICT, "username already exists"),
        _ => crate::router::response::refused("users", &error),
    }
}

// the unique rule of `users` that makes a login name one user's in a role
const USERNAME_UNIQUE: [&str; 2] = ["username", "role"];

// A user's row is written only on the main database.
fn writes(app: &AppState) -> Result<(), Failure> {
    if app.config.config_is_read_only { Err(crate::router::response::read_only()) } else { Ok(()) }
}

// `lane`: a user found by a key and read (`Lane::Keyed`), or a user's row written (`Lane::Write`).
async fn client(app: &AppState, lane: crate::postgres::Lane) -> Result<crate::postgres::Lent<'_>, Failure> {
    app.shared.get(lane).await.map_err(|error| Failure::unreachable("users", error))
}

// A statement of a route is prepared once on each connection and kept there, so a call is one
// trip to the database, not two.
async fn kept(client: &deadpool_postgres::Object, sql: &str) -> Result<tokio_postgres::Statement, Failure> {
    crate::postgres::kept(client, sql, &[]).await.map_err(refused)
}

// A role an admin gives: a number the column holds, and never the root user's.
fn role_given(role: i64) -> Result<i16, Failure> {
    match i16::try_from(role) {
        Ok(ROOT_USER_ROLE) => Err(Failure::new(StatusCode::FORBIDDEN, format!("role {ROOT_USER_ROLE} is the root user's and cannot be given"))),
        Ok(role) if role >= 1 => Ok(role),
        _ => Err(Failure::new(StatusCode::BAD_REQUEST, format!("'role' must be from 1 to {}", i16::MAX))),
    }
}

fn password_check(password: &str) -> Result<(), Failure> {
    let length = password.chars().count();
    if (PASSWORD_LENGTH_MIN..=PASSWORD_LENGTH_MAX).contains(&length) { Ok(()) } else { Err(Failure::new(StatusCode::BAD_REQUEST, format!("password must be {PASSWORD_LENGTH_MIN} to {PASSWORD_LENGTH_MAX} characters"))) }
}

fn pair_for(app: &AppState, id: i64, role: i16, permissions: &[i32]) -> Pair {
    token::pair(&app.config.config_token_secret_key, id, role, permissions, token::now_sec())
}

// `POST /signup`: a new user of a role `config_signup_role` allows, logged in at once.
pub async fn signup(app: &AppState, username: &str, password: &str, role: i64) -> Result<Pair, Failure> {
    let Some(role) = i16::try_from(role).ok().filter(|role| app.signup_role.contains(role)) else {
        return Err(Failure::new(StatusCode::FORBIDDEN, if app.signup_role.is_empty() { "signup is not allowed".to_string() } else { format!("signup is not allowed for role {role}") }));
    };
    writes(app)?;
    password_check(password)?;
    // hashed before a connection is taken: waiting for a turn to hash never holds one
    let hashed = hash(password).await?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let row = client.query_one(&kept(&client, "INSERT INTO users (username, password, role, password_changed_at) VALUES ($1, $2, $3, now()) RETURNING id, permissions").await?, &[&username, &hashed, &role]).await.map_err(refused)?;
    Ok(pair_for(app, row.get(0), role, &row.get::<_, Vec<i32>>(1)))
}

// `POST /admin/user-create`: a user of any role but the root user's, made by an admin. Only what
// a login needs is given here; the rest of the row is changed by its own routes.
pub async fn create(app: &AppState, admin: i64, username: &str, password: &str, role: i64) -> Result<Vec<u8>, Failure> {
    writes(app)?;
    let role = role_given(role)?;
    password_check(password)?;
    let hashed = hash(password).await?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("INSERT INTO users AS u (username, password, role, password_changed_at, created_by_id) VALUES ($1, $2, $3, now(), $4) RETURNING {}", app.users.admin_row);
    profile_row(Some(client.query_one(&kept(&client, &statement).await?, &[&username, &hashed, &role, &admin]).await.map_err(refused)?))
}

// `POST /login`. One answer for an unknown user and a wrong password, after the same work, so
// neither the words nor the time say which usernames exist.
pub async fn login(app: &AppState, username: &str, password: &str, role: i64) -> Result<Pair, Failure> {
    let wrong = || Failure::new(StatusCode::UNAUTHORIZED, "wrong username or password");
    let client = client(app, crate::postgres::Lane::Keyed).await?;
    let row = match i16::try_from(role) {
        Ok(role) => crate::postgres::rows(&client, "SELECT id, password, role, permissions, deactivated_at IS NOT NULL FROM users WHERE username = $1 AND role = $2", &[(&username, Type::TEXT), (&role, Type::INT2)]).await.map_err(refused)?.into_iter().next(),
        Err(_) => None,
    };
    // the connection goes back before the password is checked: that waits for a turn and takes long
    drop(client);
    let Some(row) = row else {
        matches(password, UNKNOWN.clone()).await;
        return Err(wrong());
    };
    if !matches(password, row.get(1)).await {
        return Err(wrong());
    }
    if row.get::<_, bool>(4) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "account deactivated"));
    }
    Ok(pair_for(app, row.get(0), row.get(2), &row.get::<_, Vec<i32>>(3)))
}

// `POST /token-refresh`: a refresh token for a new pair, with the user's role and permissions
// as they are now. Refused once the user is deactivated, or has changed their password or been
// logged out since the token was made (`token::ended`).
pub async fn token_refresh(app: &AppState, refresh_token: &str) -> Result<Pair, Failure> {
    let claims = token::decode(&app.config.config_token_secret_key, refresh_token, token::Kind::Refresh, token::now_sec()).map_err(|message| Failure::new(StatusCode::UNAUTHORIZED, message))?;
    let client = client(app, crate::postgres::Lane::Keyed).await?;
    let row = crate::postgres::rows(&client, &format!("SELECT role, permissions, deactivated_at IS NOT NULL, {} FROM users WHERE id = $1", token::ENDED_SQL), &[(&claims.id, Type::INT8)])
        .await
        .map_err(refused)?
        .into_iter()
        .next()
        .ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?;
    if row.get::<_, bool>(2) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "account deactivated"));
    }
    if let Some(message) = token::ended(claims.iat, row.get(3), row.get(4)) {
        return Err(Failure::new(StatusCode::UNAUTHORIZED, message));
    }
    Ok(pair_for(app, claims.id, row.get(0), &row.get::<_, Vec<i32>>(1)))
}

fn profile_row(row: Option<tokio_postgres::Row>) -> Result<Vec<u8>, Failure> {
    Ok(row.ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?.get::<_, String>(0).into_bytes())
}

// `GET /my/profile`. It is what a page calls when the user opens it, so it is the one place
// `last_active_at` is written, in the same trip as the read. On a read replica nothing can be
// written, so there it only reads.
pub async fn profile(app: &AppState, id: i64) -> Result<Vec<u8>, Failure> {
    let client = client(app, crate::postgres::Lane::Keyed).await?;
    let row = &app.users.my_row;
    let statement = if app.config.config_is_read_only { format!("SELECT {row} FROM users u WHERE id = $1") } else { format!("WITH seen AS (UPDATE users u SET last_active_at = now() WHERE id = $1 AND (last_active_at IS NULL OR last_active_at < now() - make_interval(secs => {USERS_LAST_ACTIVE_SEC})) RETURNING {row} AS line) SELECT line FROM seen UNION ALL SELECT {row} FROM users u WHERE id = $1 AND NOT EXISTS (SELECT 1 FROM seen)") };
    profile_row(crate::postgres::rows(&client, &statement, &[(&id, Type::INT8)]).await.map_err(refused)?.into_iter().next())
}

// Who a user's row is changed for. The owner, through /my: a deactivated owner is stopped, in the
// same trip. An admin, through /admin: any user, whatever their state, within the admin's reach.
#[derive(Clone, Copy)]
pub enum Changer<'a> {
    Owner,
    Admin(&'a User),
}

impl<'a> Changer<'a> {
    // the user written into `updated_by_id`
    fn by(self, id: i64) -> i64 {
        match self {
            Changer::Owner => id,
            Changer::Admin(admin) => admin.id,
        }
    }

    // the admin whose reach the change keeps to (`reach`); none for the owner
    fn admin(self) -> Option<&'a User> {
        match self {
            Changer::Owner => None,
            Changer::Admin(admin) => Some(admin),
        }
    }

    // what the UPDATE asks of the row besides its id
    fn only(self) -> &'static str {
        match self {
            Changer::Owner => " AND u.deactivated_at IS NULL",
            Changer::Admin(_) => "",
        }
    }
}

// Whether an admin is the root user, who reaches every user and gives any permission.
fn is_root(admin: &User) -> bool {
    admin.id == ROOT_USER_ID
}

// An admin other than the root user changes only a user who is not of the root user's role and
// holds no permission the admin lacks: holding the permission to change users is not holding
// every permission. Said in SQL for the UPDATE (`place`: where the admin's permissions are sent),
// and as the refusal when it changed no row (`out_of_reach`). The root user: no condition.
fn reach(admin: Option<&User>, place: usize) -> String {
    match admin {
        Some(admin) if !is_root(admin) => format!(" AND u.role <> {ROOT_USER_ROLE} AND u.permissions <@ (${place}::integer[])"),
        _ => String::new(),
    }
}

// The admin's permissions to send with a statement made by `reach`, when it asks for them.
fn reach_values(changer: Changer<'_>) -> Option<&[i32]> {
    match changer {
        Changer::Admin(admin) if !is_root(admin) => Some(&admin.permissions),
        _ => None,
    }
}

// Why a user is out of an admin's reach (`reach`); None: within it.
pub fn out_of_reach(admin: &User, id: i64, role: i16, permissions: &[i32]) -> Option<Failure> {
    if is_root(admin) {
        return None;
    }
    if role == ROOT_USER_ROLE {
        return Some(Failure::new(StatusCode::FORBIDDEN, format!("user {id} is of role {ROOT_USER_ROLE}: only the root user changes them")));
    }
    let lacking: Vec<String> = permissions.iter().filter(|permission| !admin.permissions.contains(permission)).map(i32::to_string).collect();
    (!lacking.is_empty()).then(|| Failure::new(StatusCode::FORBIDDEN, format!("user {id} holds permissions you do not ({}): only an admin holding all of them changes this user", lacking.join(", "))))
}

// An admin other than the root user gives only permissions it holds itself: the permission to
// write permissions is not every permission.
pub fn grant_check(admin: &User, permissions: &[i32]) -> Result<(), Failure> {
    let lacking: Vec<String> = permissions.iter().filter(|permission| !is_root(admin) && !admin.permissions.contains(permission)).map(i32::to_string).collect();
    if lacking.is_empty() { Ok(()) } else { Err(Failure::new(StatusCode::FORBIDDEN, format!("you cannot give permissions you do not hold: {}", lacking.join(", ")))) }
}

// The UPDATE changed no row: this says why.
async fn not_written(client: &deadpool_postgres::Object, id: i64, changer: Changer<'_>) -> Failure {
    match (client.query_opt("SELECT role, permissions FROM users WHERE id = $1", &[&id]).await, changer) {
        (Ok(Some(_)), Changer::Owner) => Failure::new(StatusCode::FORBIDDEN, "account deactivated"),
        (Ok(Some(row)), Changer::Admin(admin)) => out_of_reach(admin, id, row.get(0), &row.get::<_, Vec<i32>>(1)).unwrap_or_else(|| Failure::new(StatusCode::CONFLICT, "user is already deactivated")),
        (Ok(None), Changer::Owner) => Failure::new(StatusCode::UNAUTHORIZED, "token invalid"),
        (Ok(None), Changer::Admin(_)) => Failure::new(StatusCode::NOT_FOUND, "user not found"),
        (Err(error), _) => refused(error),
    }
}

// `PUT /my/profile-update` and `PUT /admin/user-update`: the columns the body gave, each
// with its new value, or null to clear it. Which columns a body may hold is the route's
// declaration: the columns `access.json` allows for that route (and for the routes that change
// one column each, that column). Postgres turns each JSON value into its column's type, so a
// column added to `schema.json` needs no code. Answers the row as the changer reads it.
pub async fn update(app: &AppState, id: i64, changer: Changer<'_>, given: &serde_json::Map<String, serde_json::Value>) -> Result<Vec<u8>, Failure> {
    writes(app)?;
    if given.is_empty() {
        return Err(Failure::new(StatusCode::BAD_REQUEST, "send at least one column to change"));
    }
    // two refusals that hold whoever asks: the root user keeps its login name, role and state (so
    // nobody can lock it out), and its role is given to no one else through a route
    if let Some(column) = given.keys().find(|column| id == ROOT_USER_ID && (column.as_str() == "username" || !app.users.my_update_column.contains(column))) {
        return Err(Failure::new(StatusCode::FORBIDDEN, format!("the root user's '{column}' cannot be changed")));
    }
    if let Some(role) = given.get("role").and_then(serde_json::Value::as_i64) {
        role_given(role)?;
    }
    let sets: Vec<String> = given.keys().map(|column| format!("\"{column}\" = r.\"{column}\"")).collect();
    let row = match changer {
        Changer::Owner => &app.users.my_row,
        Changer::Admin(_) => &app.users.admin_row,
    };
    let statement = format!("UPDATE users u SET {}, updated_by_id = $2::bigint FROM jsonb_populate_record(NULL::users, $3::text::jsonb) r WHERE u.id = $1{}{} RETURNING {row}", sets.join(", "), changer.only(), reach(changer.admin(), 4));
    let values = serde_json::Value::Object(given.clone()).to_string();
    let client = client(app, crate::postgres::Lane::Write).await?;
    let (by, held) = (changer.by(id), reach_values(changer));
    let mut sent: Vec<(&(dyn tokio_postgres::types::ToSql + Sync), Type)> = vec![(&id, Type::INT8), (&by, Type::INT8), (&values, Type::TEXT)];
    if let Some(held) = &held {
        sent.push((held, Type::INT4_ARRAY));
    }
    // kept on the connection like every statement (`postgres::kept`), with the types said up front
    match crate::postgres::rows(&client, &statement, &sent).await.map_err(refused)?.into_iter().next() {
        Some(row) => {
            // a token carries these: one made before says what the user no longer is or may do
            if given.keys().any(|column| USERS_TOKEN_COLUMN.contains(&column.as_str())) {
                app.ended.end(id, token::now_sec());
            }
            profile_row(Some(row))
        }
        None => Err(not_written(&client, id, changer).await),
    }
}

// `PUT /my/password-update` and `PUT /admin/user-password-update`: a new password for the user.
// Every refresh token made before stops working; the owner gets a new pair from this.
pub async fn password_update(app: &AppState, id: i64, changer: Changer<'_>, password: &str) -> Result<Pair, Failure> {
    writes(app)?;
    if id == ROOT_USER_ID {
        return Err(Failure::new(StatusCode::FORBIDDEN, "the root user's password is config_root_user_password"));
    }
    password_check(password)?;
    let hashed = hash(password).await?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("UPDATE users u SET password = $3, password_changed_at = now(), updated_by_id = $2 WHERE u.id = $1{}{} RETURNING role, permissions", changer.only(), reach(changer.admin(), 4));
    let (by, held) = (changer.by(id), reach_values(changer));
    let mut sent: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&id, &by, &hashed];
    if let Some(held) = &held {
        sent.push(held);
    }
    match client.query_opt(&kept(&client, &statement).await?, &sent).await.map_err(refused)? {
        Some(row) => {
            // ended before the new pair is made, which is dated then or after and so passes
            app.ended.end(id, token::now_sec());
            Ok(pair_for(app, id, row.get(0), &row.get::<_, Vec<i32>>(1)))
        }
        None => Err(not_written(&client, id, changer).await),
    }
}

// `PUT /my/account-deactivate` and `PUT /admin/user-deactivate`: the account is switched off, with who did it
// and why. A deactivated user cannot log in, renew a token or change their own row; only an admin
// brings them back.
pub async fn deactivate(app: &AppState, id: i64, changer: Changer<'_>, reason: &str) -> Result<(), Failure> {
    writes(app)?;
    if id == ROOT_USER_ID {
        return Err(Failure::new(StatusCode::FORBIDDEN, "the root user cannot be deactivated"));
    }
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("UPDATE users u SET deactivated_at = now(), deactivated_by_id = $2, deactivated_reason = $3, updated_by_id = $2 WHERE u.id = $1 AND u.deactivated_at IS NULL{}", reach(changer.admin(), 4));
    let (by, held) = (changer.by(id), reach_values(changer));
    let mut sent: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&id, &by, &reason];
    if let Some(held) = &held {
        sent.push(held);
    }
    match client.execute(&kept(&client, &statement).await?, &sent).await.map_err(refused)? {
        0 => Err(not_written(&client, id, changer).await),
        _ => {
            app.ended.end(id, token::now_sec());
            Ok(())
        }
    }
}

// `PUT /admin/user-activate`: a deactivated account is switched on again; who deactivated it and why
// are cleared with it.
pub async fn activate(app: &AppState, id: i64, admin: &User) -> Result<(), Failure> {
    writes(app)?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("UPDATE users u SET deactivated_at = NULL, deactivated_by_id = NULL, deactivated_reason = NULL, updated_by_id = $2 WHERE u.id = $1 AND u.deactivated_at IS NOT NULL{}", reach(Some(admin), 3));
    let held = reach_values(Changer::Admin(admin));
    let mut sent: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&id, &admin.id];
    if let Some(held) = &held {
        sent.push(held);
    }
    match client.execute(&kept(&client, &statement).await?, &sent).await.map_err(refused)? {
        0 => match client.query_opt("SELECT role, permissions FROM users WHERE id = $1", &[&id]).await.map_err(refused)? {
            Some(row) => Err(out_of_reach(admin, id, row.get(0), &row.get::<_, Vec<i32>>(1)).unwrap_or_else(|| Failure::new(StatusCode::CONFLICT, "user is not deactivated"))),
            None => Err(Failure::new(StatusCode::NOT_FOUND, "user not found")),
        },
        _ => Ok(()),
    }
}

// `POST /my/logout` and `PUT /admin/user-logout`: the user's sessions are ended. Nothing is
// stored of a token, so the moment is written (`session_ended_at`) and every token made before it
// stops counting (`token::ended`): a refresh token at `/token-refresh`, an access token at once on
// a route that reads the user (`user_check_mode` `postgres`), and on this server at once on any
// other (`token::Ended`; on another server when it ends). Any
// user, the root user too: they log in again, so nobody is locked out by it.
pub async fn logout(app: &AppState, id: i64, changer: Changer<'_>) -> Result<(), Failure> {
    writes(app)?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("UPDATE users u SET session_ended_at = now() WHERE u.id = $1{}", reach(changer.admin(), 2));
    let held = reach_values(changer);
    let mut sent: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&id];
    if let Some(held) = &held {
        sent.push(held);
    }
    match client.execute(&kept(&client, &statement).await?, &sent).await.map_err(refused)? {
        0 => Err(not_written(&client, id, changer).await),
        _ => {
            app.ended.end(id, token::now_sec());
            Ok(())
        }
    }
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

    // An admin other than the root user gives only what it holds and reaches only users holding no
    // more; the root user reaches everyone, and gives anything.
    #[test]
    fn an_admin_reaches_only_users_holding_no_more_than_it_does() {
        let admin = User { id: 7, role: 2, permissions: vec![13, 18] };
        let root = User { id: ROOT_USER_ID, role: ROOT_USER_ROLE, permissions: vec![13, 18, 51] };
        let refusal = |failure: Option<Failure>| failure.map(|failure| (failure.0, failure.1));
        assert!(out_of_reach(&admin, 9, 2, &[13]).is_none() && out_of_reach(&admin, 9, 3, &[]).is_none() && out_of_reach(&admin, 7, 2, &[13, 18]).is_none());
        assert_eq!(refusal(out_of_reach(&admin, 9, 2, &[13, 51, 52])), Some((StatusCode::FORBIDDEN, "user 9 holds permissions you do not (51, 52): only an admin holding all of them changes this user".to_string())));
        assert_eq!(refusal(out_of_reach(&admin, 9, ROOT_USER_ROLE, &[])), Some((StatusCode::FORBIDDEN, format!("user 9 is of role {ROOT_USER_ROLE}: only the root user changes them"))));
        assert!(out_of_reach(&root, 9, 2, &[99]).is_none());
        assert!(grant_check(&admin, &[18]).is_ok() && grant_check(&admin, &[]).is_ok() && grant_check(&root, &[13, 99]).is_ok());
        assert_eq!(grant_check(&admin, &[13, 51, 99]).map_err(|failure| (failure.0, failure.1)), Err((StatusCode::FORBIDDEN, "you cannot give permissions you do not hold: 51, 99".to_string())));
        // in SQL: the root user asks nothing more of the row
        assert_eq!(reach(Some(&root), 4), "");
        assert_eq!(reach(None, 4), "");
        assert_eq!(reach(Some(&admin), 4), format!(" AND u.role <> {ROOT_USER_ROLE} AND u.permissions <@ ($4::integer[])"));
    }

}
