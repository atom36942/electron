// The users of the project. For now: passwords, and the root user.

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use deadpool_postgres::Pool;

use crate::constant::{ROOT_USER_ID, ROOT_USER_ROLE, ROOT_USER_USERNAME};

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
