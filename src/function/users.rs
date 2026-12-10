// Users: passwords, root user, signup, login, a user's own row, admin changes.

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use axum::http::StatusCode;
use deadpool_postgres::Pool;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::Type;

use crate::constant::{USERS_TOKEN_COLUMN, PASSWORD_CURRENT_INPUT, PASSWORD_HASH_CONCURRENT_MAX, PASSWORD_HASH_ITERATIONS, PASSWORD_HASH_MEMORY_KB, PASSWORD_HASH_PARALLELISM, PASSWORD_LENGTH_MAX, PASSWORD_LENGTH_MIN, ROOT_USER_ID, ROOT_USER_ROLE, ROOT_USER_USERNAME, USERS_LAST_ACTIVE_SEC};
use crate::function::encode::Answered;
use crate::function::statement::Allowed;
use crate::router::middleware::User;
use crate::router::response::Failure;
use crate::function::token::{self, Pair};
use crate::AppState;

fn hasher() -> Argon2<'static> {
    let params = Params::new(PASSWORD_HASH_MEMORY_KB, PASSWORD_HASH_ITERATIONS, PASSWORD_HASH_PARALLELISM, None).expect("the password hash constants are valid");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

// Unknown-user login is checked against this, so it takes as long as a real one.
static UNKNOWN: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| password_hash("unknown").unwrap_or_default());

// At startup, so the first login does not pay.
pub fn prepare() {
    std::sync::LazyLock::force(&UNKNOWN);
}

// Argon2: the hash carries its salt and settings.
pub fn password_hash(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    hasher().hash_password(password.as_bytes(), &salt).map(|hash| hash.to_string()).map_err(|error| format!("password cannot be hashed: {error}"))
}

pub fn password_is(password: &str, stored: &str) -> bool {
    PasswordHash::new(stored).is_ok_and(|hash| hasher().verify_password(password.as_bytes(), &hash).is_ok())
}

// Each start (not read-only) ensures the root user, `.env` password (always wins; a new one ends root's sessions), every route
// permission in `api.json` now. Returns what was done.
pub async fn root_set(pool: &Pool, password: &str, permissions: &[i32]) -> Result<String, String> {
    let failed = |error: tokio_postgres::Error| format!("root user cannot be set: {}", crate::postgres::described(&error));
    let mut client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    const READ: &str = "SELECT password, permissions FROM users WHERE id = $1";
    let row = match client.query_opt(READ, &[&ROOT_USER_ID]).await.map_err(failed)? {
        Some(row) => row,
        None => {
            // id written explicitly, so the sequence is moved past it. Two servers starting on a new database at once: the second writer finds the row and continues, as a later start would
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
        client.execute("UPDATE users SET password = $1, password_changed_at = now(), session = session + 1 WHERE id = $2", &[&password_hash(password)?, &ROOT_USER_ID]).await.map_err(failed)?;
        done.push("password set (its sessions ended)");
    }
    if row.get::<_, Vec<i32>>(1) != permissions {
        client.execute("UPDATE users SET permissions = $1 WHERE id = $2", &[&permissions, &ROOT_USER_ID]).await.map_err(failed)?;
        done.push("permissions set");
    }
    Ok(if done.is_empty() { "unchanged".to_string() } else { done.join(", ") })
}

// At start: a permission is a route's id, so an id no `is_permission` route has (its route removed, or no longer a permission)
// is taken from every user before another route could be given it. Answers how many users held one.
pub async fn permissions_kept(pool: &Pool, permissions: &[i32]) -> Result<u64, String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    let statement = "UPDATE users SET permissions = ARRAY(SELECT held FROM unnest(permissions) WITH ORDINALITY AS list(held, position) WHERE held = ANY($1) ORDER BY position) WHERE NOT permissions <@ $1";
    client.execute(statement, &[&permissions]).await.map_err(|error| format!("permissions no route has cannot be removed: {}", crate::postgres::described(&error)))
}

// Hashing is slow and memory-hungry by design: off the request threads, capped, else a login burst could take all memory.
static HASHING: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(PASSWORD_HASH_CONCURRENT_MAX)));

async fn hash(password: &str) -> Result<String, Failure> {
    let password = password.to_string();
    // owned permit: a caller that leaves does not free it while the hash runs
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

// As every route answers it (`response::refused`), except a taken login name in its role.
fn refused(error: tokio_postgres::Error) -> Failure {
    static USERNAME_RULE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| crate::postgres::schema::unique_name(crate::postgres::schema::TABLE_USERS, &USERNAME_UNIQUE.map(str::to_string), None));
    match error.as_db_error() {
        Some(database) if database.code() == &SqlState::UNIQUE_VIOLATION && database.constraint() == Some(USERNAME_RULE.as_str()) => Failure::new(StatusCode::CONFLICT, "username already exists"),
        _ => crate::router::response::refused("users", &error),
    }
}

const USERNAME_UNIQUE: [&str; 2] = ["username", "role"];

fn writes(app: &AppState) -> Result<(), Failure> {
    if app.config.is_read_only { Err(crate::router::response::read_only()) } else { Ok(()) }
}

// `Lane::Keyed` for a keyed read, `Lane::Write` for a write.
async fn client(app: &AppState, lane: crate::postgres::Lane) -> Result<crate::postgres::Lent<'_>, Failure> {
    app.shared.get(lane).await.map_err(|error| Failure::unreachable("users", error))
}

// Prepared once per connection: a call is one trip, not two.
async fn kept(client: &deadpool_postgres::Object, sql: &str) -> Result<tokio_postgres::Statement, Failure> {
    crate::postgres::kept(client, sql, &[]).await.map_err(refused)
}

// Never the root user's role.
fn role_given(role: i64) -> Result<i16, Failure> {
    match i16::try_from(role) {
        Ok(ROOT_USER_ROLE) => Err(Failure::new(StatusCode::FORBIDDEN, format!("role {ROOT_USER_ROLE} is the root user's and cannot be given"))),
        Ok(role) if role > ROOT_USER_ROLE => Ok(role),
        _ => Err(Failure::new(StatusCode::BAD_REQUEST, format!("'role' must be from {} to {}", ROOT_USER_ROLE + 1, i16::MAX))),
    }
}

fn password_check(password: &str) -> Result<(), Failure> {
    let length = password.chars().count();
    if (PASSWORD_LENGTH_MIN..=PASSWORD_LENGTH_MAX).contains(&length) { Ok(()) } else { Err(Failure::new(StatusCode::BAD_REQUEST, format!("password must be {PASSWORD_LENGTH_MIN} to {PASSWORD_LENGTH_MAX} characters"))) }
}

fn pair_for(app: &AppState, id: i64, role: i16, permissions: &[i32], session: i32) -> Pair {
    token::pair(&app.config.config_token_secret_key, id, role, permissions, session, token::now_sec())
}

// `POST /signup`: role must be allowed by `signup_role`; logged in at once. `given`: profile columns its `access` allows, in the same insert.
pub async fn signup(app: &AppState, username: &str, password: &str, role: i64, given: &serde_json::Map<String, serde_json::Value>, allowed: &Allowed) -> Result<Pair, Failure> {
    let Some(role) = i16::try_from(role).ok().filter(|role| app.signup_role.contains(role)) else {
        return Err(Failure::new(StatusCode::FORBIDDEN, if app.signup_role.is_empty() { "signup is not allowed".to_string() } else { format!("signup is not allowed for role {role}") }));
    };
    writes(app)?;
    password_check(password)?;
    allowed.ask().await?;
    // hash before taking a connection: waiting to hash never holds one
    let hashed = hash(password).await?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    // Postgres casts each JSON value, as in `update`
    let columns: String = given.keys().map(|column| format!(", \"{column}\"")).collect();
    let values: String = given.keys().map(|column| format!(", r.\"{column}\"")).collect();
    let statement = format!("INSERT INTO users (username, password, role, password_changed_at{columns}) SELECT $1::text, $2::text, $3::smallint, now(){values} FROM jsonb_populate_record(NULL::users, $4::text::jsonb) r RETURNING id, permissions, session");
    let profile = serde_json::Value::Object(given.clone()).to_string();
    let row = client.query_one(&kept(&client, &statement).await?, &[&username, &hashed, &role, &profile]).await.map_err(refused)?;
    Ok(pair_for(app, row.get(0), role, &row.get::<_, Vec<i32>>(1), row.get(2)))
}

// `POST /admin/user-create`: any role but root's. Only login fields; the rest via their own routes.
pub async fn create(app: &AppState, admin: i64, username: &str, password: &str, role: i64, allowed: &Allowed) -> Result<Vec<u8>, Failure> {
    writes(app)?;
    let role = role_given(role)?;
    password_check(password)?;
    allowed.ask().await?;
    let hashed = hash(password).await?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("INSERT INTO users AS u (username, password, role, password_changed_at, created_by_id) VALUES ($1, $2, $3, now(), $4) RETURNING {}", app.users.admin_row.selected("u"));
    profile_row(Some(client.query_one(&kept(&client, &statement).await?, &[&username, &hashed, &role, &admin]).await.map_err(refused)?), &app.users.admin_row)
}

// `POST /login`. Same answer and same work for unknown user and wrong password: words and time reveal no usernames.
pub async fn login(app: &AppState, username: &str, password: &str, role: i64, allowed: &Allowed) -> Result<Pair, Failure> {
    let wrong = || Failure::new(StatusCode::UNAUTHORIZED, "wrong username or password");
    let client = client(app, crate::postgres::Lane::Keyed).await?;
    let row = match i16::try_from(role) {
        Ok(role) => crate::postgres::rows(&client, "SELECT id, password, role, permissions, deactivated_at IS NOT NULL, session FROM users WHERE username = $1 AND role = $2", &[(&username, Type::TEXT), (&role, Type::INT2)]).await.map_err(refused)?.into_iter().next(),
        Err(_) => None,
    };
    // return the connection before the slow, queued hash check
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
    allowed.ask().await?;
    Ok(pair_for(app, row.get(0), row.get(2), &row.get::<_, Vec<i32>>(3), row.get(5)))
}

// `POST /token-refresh`: new pair with current role and permissions. Refused if deactivated, or of an ended session (`token::ended`).
pub async fn token_refresh(app: &AppState, refresh_token: &str, allowed: &Allowed) -> Result<Pair, Failure> {
    let claims = token::decode(&app.config.config_token_secret_key, refresh_token, token::Kind::Refresh, token::now_sec()).map_err(|message| Failure::new(StatusCode::UNAUTHORIZED, message))?;
    let client = client(app, crate::postgres::Lane::Keyed).await?;
    let row = crate::postgres::rows(&client, "SELECT role, permissions, deactivated_at IS NOT NULL, session FROM users WHERE id = $1", &[(&claims.id, Type::INT8)])
        .await
        .map_err(refused)?
        .into_iter()
        .next()
        .ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?;
    if row.get::<_, bool>(2) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "account deactivated"));
    }
    if let Some(message) = token::ended(&claims, row.get(3)) {
        return Err(Failure::new(StatusCode::UNAUTHORIZED, message));
    }
    drop(client);
    allowed.ask().await?;
    Ok(pair_for(app, claims.id, row.get(0), &row.get::<_, Vec<i32>>(1), claims.session))
}

// `/my` changes of the login itself (password, username, deactivation) take the current password too, so a stolen access
// token alone never takes the account. Checked on the hashing queue, as a login.
pub async fn password_current_check(app: &AppState, id: i64, password_current: &str) -> Result<(), Failure> {
    let client = client(app, crate::postgres::Lane::Keyed).await?;
    let stored = crate::postgres::rows(&client, "SELECT password FROM users WHERE id = $1", &[(&id, Type::INT8)]).await.map_err(refused)?.into_iter().next().map(|row| row.get::<_, String>(0));
    // return the connection before the slow, queued hash check
    drop(client);
    let stored = stored.ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?;
    if matches(password_current, stored).await { Ok(()) } else { Err(Failure::new(StatusCode::FORBIDDEN, format!("'{PASSWORD_CURRENT_INPUT}' is wrong"))) }
}

fn profile_row(row: Option<tokio_postgres::Row>, answered: &Answered) -> Result<Vec<u8>, Failure> {
    let row = row.ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?;
    answered.rows(&[row], false).ok_or_else(|| {
        eprintln!("electron: users: a column of 'users' has a type that cannot be written");
        Failure::internal()
    })
}

// `GET /my/profile`: called when a page opens, so the one place `last_active_at` is written, same trip. Read-only on a replica.
pub async fn profile(app: &AppState, id: i64) -> Result<Vec<u8>, Failure> {
    let client = client(app, crate::postgres::Lane::Keyed).await?;
    let row = app.users.my_row.selected("u");
    let statement = if app.config.is_read_only { format!("SELECT {row} FROM users u WHERE id = $1") } else { format!("WITH seen AS (UPDATE users u SET last_active_at = now() WHERE id = $1 AND (last_active_at IS NULL OR last_active_at < now() - make_interval(secs => {USERS_LAST_ACTIVE_SEC})) RETURNING {row}) SELECT * FROM seen UNION ALL SELECT {row} FROM users u WHERE id = $1 AND NOT EXISTS (SELECT 1 FROM seen)") };
    profile_row(crate::postgres::rows(&client, &statement, &[(&id, Type::INT8)]).await.map_err(refused)?.into_iter().next(), &app.users.my_row)
}

// Owner (/my): a deactivated owner is stopped in the same trip. Admin (/admin): any state, within the admin's reach.
#[derive(Clone, Copy)]
pub enum Changer<'a> {
    Owner,
    Admin(&'a User),
}

impl<'a> Changer<'a> {
    // `updated_by_id`
    fn by(self, id: i64) -> i64 {
        match self {
            Changer::Owner => id,
            Changer::Admin(admin) => admin.id,
        }
    }

    // None for the owner
    fn admin(self) -> Option<&'a User> {
        match self {
            Changer::Owner => None,
            Changer::Admin(admin) => Some(admin),
        }
    }

    // UPDATE's condition besides the id
    fn only(self) -> &'static str {
        match self {
            Changer::Owner => " AND u.deactivated_at IS NULL",
            Changer::Admin(_) => "",
        }
    }
}

// The root user reaches every user and gives any permission.
fn is_root(admin: &User) -> bool {
    admin.id == ROOT_USER_ID
}

// A non-root admin changes only users not of root's role holding no permission the admin lacks (permission to change users is not every permission).
// SQL for the UPDATE (`place`: admin's permissions param) and the refusal when no row changed (`out_of_reach`). Root: no condition.
fn reach(admin: Option<&User>, place: usize) -> String {
    match admin {
        Some(admin) if !is_root(admin) => format!(" AND u.role <> {ROOT_USER_ROLE} AND u.permissions <@ (${place}::integer[])"),
        _ => String::new(),
    }
}

fn reach_values(changer: Changer<'_>) -> Option<&[i32]> {
    match changer {
        Changer::Admin(admin) if !is_root(admin) => Some(&admin.permissions),
        _ => None,
    }
}

// None: within reach. One answer for every user out of reach: it tells nothing of their role or permissions.
pub fn out_of_reach(admin: &User, id: i64, role: i16, permissions: &[i32]) -> Option<Failure> {
    let is_reached = is_root(admin) || (role != ROOT_USER_ROLE && permissions.iter().all(|permission| admin.permissions.contains(permission)));
    (!is_reached).then(|| out_of_reach_refusal(id))
}

fn out_of_reach_refusal(id: i64) -> Failure {
    Failure::new(StatusCode::FORBIDDEN, format!("user {id} is out of your reach"))
}

// A non-root admin grants only permissions it holds.
pub fn grant_check(admin: &User, permissions: &[i32]) -> Result<(), Failure> {
    let lacking: Vec<String> = permissions.iter().filter(|permission| !is_root(admin) && !admin.permissions.contains(permission)).map(i32::to_string).collect();
    if lacking.is_empty() { Ok(()) } else { Err(Failure::new(StatusCode::FORBIDDEN, format!("you cannot give permissions you do not hold: {}", lacking.join(", ")))) }
}

// Why the UPDATE changed no row. `conflict`: the route's state condition, when it has one (deactivate); else a user within
// reach was moved out of it meanwhile (its permissions changed), and is answered as out of reach.
async fn not_written(client: &deadpool_postgres::Object, id: i64, changer: Changer<'_>, conflict: Option<&str>) -> Failure {
    match (client.query_opt("SELECT role, permissions FROM users WHERE id = $1", &[&id]).await, changer) {
        (Ok(Some(_)), Changer::Owner) => Failure::new(StatusCode::FORBIDDEN, "account deactivated"),
        (Ok(Some(row)), Changer::Admin(admin)) => out_of_reach(admin, id, row.get(0), &row.get::<_, Vec<i32>>(1)).unwrap_or_else(|| match conflict {
            Some(conflict) => Failure::new(StatusCode::CONFLICT, conflict),
            None => out_of_reach_refusal(id),
        }),
        (Ok(None), Changer::Owner) => Failure::new(StatusCode::UNAUTHORIZED, "token invalid"),
        (Ok(None), Changer::Admin(_)) => Failure::new(StatusCode::NOT_FOUND, "user not found"),
        (Err(error), _) => refused(error),
    }
}

// With a project's check (`Allowed`), what Electron refuses of the user is read first, so its refusal comes before the check's:
// not there, out of an admin's reach, the owner deactivated, and `conflict`: the route's state refusal (deactivate's
// `(true, ..)` when deactivated, activate's `(false, ..)`). The write keeps its own conditions: this read only orders refusals.
async fn reached(app: &AppState, id: i64, changer: Changer<'_>, allowed: &Allowed, conflict: Option<(bool, &str)>) -> Result<(), Failure> {
    if !allowed.is_written() {
        return Ok(());
    }
    let client = client(app, crate::postgres::Lane::Keyed).await?;
    let row = crate::postgres::rows(&client, "SELECT role, permissions, deactivated_at IS NOT NULL FROM users WHERE id = $1", &[(&id, Type::INT8)]).await.map_err(refused)?.into_iter().next();
    drop(client);
    let refusal = match (&row, changer) {
        (None, Changer::Owner) => Some(Failure::new(StatusCode::UNAUTHORIZED, "token invalid")),
        (None, Changer::Admin(_)) => Some(Failure::new(StatusCode::NOT_FOUND, "user not found")),
        (Some(row), Changer::Owner) => row.get::<_, bool>(2).then(|| Failure::new(StatusCode::FORBIDDEN, "account deactivated")),
        (Some(row), Changer::Admin(admin)) => out_of_reach(admin, id, row.get(0), &row.get::<_, Vec<i32>>(1)),
    };
    let state = row.as_ref().and_then(|row| conflict.filter(|(is_deactivated, _)| row.get::<_, bool>(2) == *is_deactivated)).map(|(_, conflict)| Failure::new(StatusCode::CONFLICT, conflict));
    match refusal.or(state) {
        Some(refusal) => Err(refusal),
        None => allowed.ask().await,
    }
}

// `PUT /my/profile-update` and `PUT /admin/user-update`: given columns, null clears. Allowed columns: the route's `access` (one column for single-column routes).
// Postgres casts each JSON value, so a new `schema.json` column needs no code. Answers the row as the changer reads it.
pub async fn update(app: &AppState, id: i64, changer: Changer<'_>, given: &serde_json::Map<String, serde_json::Value>, allowed: &Allowed) -> Result<Vec<u8>, Failure> {
    writes(app)?;
    if given.is_empty() {
        return Err(Failure::new(StatusCode::BAD_REQUEST, "send at least one column to change"));
    }
    // for anyone: root keeps its login name, role and state (cannot be locked out), and nobody else gets root's role via a route
    if let Some(column) = given.keys().find(|column| id == ROOT_USER_ID && (column.as_str() == "username" || !app.users.my_update_column.contains(column))) {
        return Err(Failure::new(StatusCode::FORBIDDEN, format!("the root user's '{column}' cannot be changed")));
    }
    if let Some(role) = given.get("role").and_then(serde_json::Value::as_i64) {
        role_given(role)?;
    }
    reached(app, id, changer, allowed, None).await?;
    let sets: Vec<String> = given.keys().map(|column| format!("\"{column}\" = r.\"{column}\"")).collect();
    let answered = match changer {
        Changer::Owner => &app.users.my_row,
        Changer::Admin(_) => &app.users.admin_row,
    };
    let statement = format!("UPDATE users u SET {}, updated_by_id = $2::bigint FROM jsonb_populate_record(NULL::users, $3::text::jsonb) r WHERE u.id = $1{}{} RETURNING {}", sets.join(", "), changer.only(), reach(changer.admin(), 4), answered.selected("u"));
    let values = serde_json::Value::Object(given.clone()).to_string();
    let client = client(app, crate::postgres::Lane::Write).await?;
    let (by, held) = (changer.by(id), reach_values(changer));
    let mut sent: Vec<(&(dyn tokio_postgres::types::ToSql + Sync), Type)> = vec![(&id, Type::INT8), (&by, Type::INT8), (&values, Type::TEXT)];
    if let Some(held) = &held {
        sent.push((held, Type::INT4_ARRAY));
    }
    // kept on the connection (`postgres::kept`), types given up front
    match crate::postgres::rows(&client, &statement, &sent).await.map_err(refused)?.into_iter().next() {
        Some(row) => {
            // a token carries these: older tokens are now wrong, so end them
            if given.keys().any(|column| USERS_TOKEN_COLUMN.contains(&column.as_str())) {
                app.ended.end(id, token::now_sec());
            }
            profile_row(Some(row), answered)
        }
        None => Err(not_written(&client, id, changer, None).await),
    }
}

// `PUT /my/password-update` and `PUT /admin/user-password-update`: a new session (every older token stops); the owner gets a new pair.
pub async fn password_update(app: &AppState, id: i64, changer: Changer<'_>, password: &str, allowed: &Allowed) -> Result<Pair, Failure> {
    writes(app)?;
    if id == ROOT_USER_ID {
        return Err(Failure::new(StatusCode::FORBIDDEN, "the root user's password is config_root_user_password"));
    }
    password_check(password)?;
    reached(app, id, changer, allowed, None).await?;
    let hashed = hash(password).await?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("UPDATE users u SET password = $3, password_changed_at = now(), session = u.session + 1, updated_by_id = $2 WHERE u.id = $1{}{} RETURNING role, permissions, session", changer.only(), reach(changer.admin(), 4));
    let (by, held) = (changer.by(id), reach_values(changer));
    let mut sent: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&id, &by, &hashed];
    if let Some(held) = &held {
        sent.push(held);
    }
    match client.query_opt(&kept(&client, &statement).await?, &sent).await.map_err(refused)? {
        Some(row) => {
            // before the new pair, which is dated at or after and so passes
            app.ended.end(id, token::now_sec());
            Ok(pair_for(app, id, row.get(0), &row.get::<_, Vec<i32>>(1), row.get(2)))
        }
        None => Err(not_written(&client, id, changer, None).await),
    }
}

// the state refusals of deactivate and activate
const ALREADY_DEACTIVATED: &str = "user is already deactivated";
const NOT_DEACTIVATED: &str = "user is not deactivated";

// `PUT /my/account-deactivate` and `PUT /admin/user-deactivate`, with who and why. Deactivated: no login, refresh or own-row change; only an admin reactivates.
// A new session too: tokens from before stay ended after a reactivation.
pub async fn deactivate(app: &AppState, id: i64, changer: Changer<'_>, reason: &str, allowed: &Allowed) -> Result<(), Failure> {
    writes(app)?;
    if id == ROOT_USER_ID {
        return Err(Failure::new(StatusCode::FORBIDDEN, "the root user cannot be deactivated"));
    }
    reached(app, id, changer, allowed, Some((true, ALREADY_DEACTIVATED))).await?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("UPDATE users u SET deactivated_at = now(), deactivated_by_id = $2, deactivated_reason = $3, session = u.session + 1, updated_by_id = $2 WHERE u.id = $1 AND u.deactivated_at IS NULL{}", reach(changer.admin(), 4));
    let (by, held) = (changer.by(id), reach_values(changer));
    let mut sent: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&id, &by, &reason];
    if let Some(held) = &held {
        sent.push(held);
    }
    match client.execute(&kept(&client, &statement).await?, &sent).await.map_err(refused)? {
        0 => Err(not_written(&client, id, changer, Some(ALREADY_DEACTIVATED)).await),
        _ => {
            app.ended.end(id, token::now_sec());
            Ok(())
        }
    }
}

// `PUT /admin/user-activate`: clears who deactivated and why.
pub async fn activate(app: &AppState, id: i64, admin: &User, allowed: &Allowed) -> Result<(), Failure> {
    writes(app)?;
    reached(app, id, Changer::Admin(admin), allowed, Some((false, NOT_DEACTIVATED))).await?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("UPDATE users u SET deactivated_at = NULL, deactivated_by_id = NULL, deactivated_reason = NULL, updated_by_id = $2 WHERE u.id = $1 AND u.deactivated_at IS NOT NULL{}", reach(Some(admin), 3));
    let held = reach_values(Changer::Admin(admin));
    let mut sent: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&id, &admin.id];
    if let Some(held) = &held {
        sent.push(held);
    }
    match client.execute(&kept(&client, &statement).await?, &sent).await.map_err(refused)? {
        0 => match client.query_opt("SELECT role, permissions FROM users WHERE id = $1", &[&id]).await.map_err(refused)? {
            Some(row) => Err(out_of_reach(admin, id, row.get(0), &row.get::<_, Vec<i32>>(1)).unwrap_or_else(|| Failure::new(StatusCode::CONFLICT, NOT_DEACTIVATED))),
            None => Err(Failure::new(StatusCode::NOT_FOUND, "user not found")),
        },
        _ => Ok(()),
    }
}

// `POST /my/logout` and `PUT /admin/user-logout`. Tokens are not stored: a new `session` ends every older token (`token::ended`):
// refresh at `/token-refresh`, access at once on `user_check_mode` `postgres` routes, and on this server on any route (`token::Ended`; other servers when it expires).
// Root too: they just log in again.
pub async fn logout(app: &AppState, id: i64, changer: Changer<'_>, allowed: &Allowed) -> Result<(), Failure> {
    writes(app)?;
    reached(app, id, changer, allowed, None).await?;
    let client = client(app, crate::postgres::Lane::Write).await?;
    let statement = format!("UPDATE users u SET session = u.session + 1 WHERE u.id = $1{}", reach(changer.admin(), 2));
    let held = reach_values(changer);
    let mut sent: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&id];
    if let Some(held) = &held {
        sent.push(held);
    }
    match client.execute(&kept(&client, &statement).await?, &sent).await.map_err(refused)? {
        0 => Err(not_written(&client, id, changer, None).await),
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

    // Non-root admin gives only what it holds and reaches only users holding no more; root reaches all, gives anything.
    #[test]
    fn an_admin_reaches_only_users_holding_no_more_than_it_does() {
        let admin = User { id: 7, role: 2, permissions: vec![13, 18] };
        let root = User { id: ROOT_USER_ID, role: ROOT_USER_ROLE, permissions: vec![13, 18, 51] };
        let refusal = |failure: Option<Failure>| failure.map(|failure| (failure.0, failure.1));
        assert!(out_of_reach(&admin, 9, 2, &[13]).is_none() && out_of_reach(&admin, 9, 3, &[]).is_none() && out_of_reach(&admin, 7, 2, &[13, 18]).is_none());
        // one answer, naming neither role nor permissions
        assert_eq!(refusal(out_of_reach(&admin, 9, 2, &[13, 51, 52])), Some((StatusCode::FORBIDDEN, "user 9 is out of your reach".to_string())));
        assert_eq!(refusal(out_of_reach(&admin, 9, ROOT_USER_ROLE, &[])), Some((StatusCode::FORBIDDEN, "user 9 is out of your reach".to_string())));
        assert!(out_of_reach(&root, 9, 2, &[99]).is_none());
        assert!(grant_check(&admin, &[18]).is_ok() && grant_check(&admin, &[]).is_ok() && grant_check(&root, &[13, 99]).is_ok());
        assert_eq!(grant_check(&admin, &[13, 51, 99]).map_err(|failure| (failure.0, failure.1)), Err((StatusCode::FORBIDDEN, "you cannot give permissions you do not hold: 51, 99".to_string())));
        // root: no condition
        assert_eq!(reach(Some(&root), 4), "");
        assert_eq!(reach(None, 4), "");
        assert_eq!(reach(Some(&admin), 4), format!(" AND u.role <> {ROOT_USER_ROLE} AND u.permissions <@ ($4::integer[])"));
    }

}
