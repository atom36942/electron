// Login token pair, JWT HS256 signed with `config_token_secret_key`. Nothing stored: the signature proves it.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::constant::tuned;

// {"alg":"HS256","typ":"JWT"}
const HEAD: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9";

// Access token sent with every request; refresh token only to get a new pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claims {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub role: i16,
    pub permissions: Vec<i32>,
    // `users.session` when made: logout, a password change and deactivation add one, ending every token made before
    pub session: i32,
    pub iat: u64,
    pub exp: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Access,
    Refresh,
}

// Login, signup and refresh answer.
#[derive(Serialize)]
pub struct Pair {
    pub access_token: String,
    pub refresh_token: String,
    pub access_token_expires_at: u64,
    pub refresh_token_expires_at: u64,
}

pub fn now_sec() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

pub fn pair(secret: &str, id: i64, role: i16, permissions: &[i32], session: i32, now: u64) -> Pair {
    let make = |kind, exp| encode(secret, &Claims { id, kind, role, permissions: permissions.to_vec(), session, iat: now, exp });
    let (access_token_expires_at, refresh_token_expires_at) = (now + tuned().access_token_expire_sec, now + tuned().refresh_token_expire_sec);
    Pair { access_token: make(Kind::Access, access_token_expires_at), refresh_token: make(Kind::Refresh, refresh_token_expires_at), access_token_expires_at, refresh_token_expires_at }
}

fn signer(secret: &str) -> Hmac<Sha256> {
    Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("a key of any length is accepted")
}

fn encode(secret: &str, claims: &Claims) -> String {
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).expect("claims are written as JSON"));
    let mut signer = signer(secret);
    signer.update(format!("{HEAD}.{body}").as_bytes());
    format!("{HEAD}.{body}.{}", URL_SAFE_NO_PAD.encode(signer.finalize().into_bytes()))
}

// Signed here, of `kind`, not expired.
pub fn decode(secret: &str, token: &str, kind: Kind, now: u64) -> Result<Claims, &'static str> {
    const INVALID: &str = "token invalid";
    let (signed, signature) = token.rsplit_once('.').ok_or(INVALID)?;
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| INVALID)?;
    let mut signer = signer(secret);
    signer.update(signed.as_bytes());
    // constant time
    signer.verify_slice(&signature).map_err(|_| INVALID)?;
    let body = signed.strip_prefix(HEAD).and_then(|rest| rest.strip_prefix('.')).ok_or(INVALID)?;
    let claims: Claims = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).map_err(|_| INVALID)?).map_err(|_| INVALID)?;
    if claims.kind != kind {
        return Err(INVALID);
    }
    if claims.exp <= now {
        return Err("token expired");
    }
    Ok(claims)
}

// A token made in an earlier session of its user (`users.session` moved on since) is ended: compared exactly, no clock.
pub fn ended(claims: &Claims, session: i32) -> Option<&'static str> {
    (claims.session != session).then_some("session ended: log in again")
}

// Per-user time this server last ended tokens (logout, deactivation, password/role/permission change).
// Token-only routes (`user_check_mode: token`) refuse older access tokens (`middleware::user_check`). Refresh and `postgres` routes are checked against the row (`ended`); refresh returns current role and permissions.
// In memory, per process: other servers and restarts don't know; narrows the window, bounded by access-token life. Entries past that life dropped (`cleanup`).
pub struct Ended(std::sync::Mutex<std::collections::HashMap<i64, u64>>);

impl Ended {
    pub fn new() -> Ended {
        Ended(std::sync::Mutex::default())
    }

    pub fn end(&self, id: i64, now: u64) {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, now);
    }

    // a token made in the same second passes: it is the one the change issued (a new password answers a new pair)
    pub fn is_ended(&self, id: i64, iat: u64) -> bool {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id).is_some_and(|ended| iat < *ended)
    }

    pub fn cleanup(&self, now: u64) {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|_, ended| *ended + tuned().access_token_expire_sec > now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    // Ended at 1000: earlier refused, then or later not, other users never; dropped once all earlier tokens expired.
    #[test]
    fn a_token_made_before_its_user_was_ended_is_refused_until_it_would_have_ended() {
        let ended = Ended::new();
        ended.end(7, 1000);
        assert!(ended.is_ended(7, 999) && !ended.is_ended(7, 1000) && !ended.is_ended(7, 1001) && !ended.is_ended(8, 999));
        ended.cleanup(1000 + tuned().access_token_expire_sec - 1);
        assert!(ended.is_ended(7, 999));
        ended.cleanup(1000 + tuned().access_token_expire_sec);
        assert!(!ended.is_ended(7, 999) && ended.0.lock().unwrap().is_empty());
    }

    #[test]
    fn a_token_is_read_only_when_signed_here_of_its_kind_and_in_time() {
        let pair = pair(SECRET, 7, 2, &[3, 4], 5, 1000);
        assert_eq!((pair.access_token_expires_at, pair.refresh_token_expires_at), (1000 + tuned().access_token_expire_sec, 1000 + tuned().refresh_token_expire_sec));
        let claims = decode(SECRET, &pair.access_token, Kind::Access, 1001).unwrap();
        assert_eq!((claims.id, claims.role, claims.permissions.as_slice(), claims.session, claims.iat), (7, 2, [3, 4].as_slice(), 5, 1000));
        assert_eq!(decode(SECRET, &pair.refresh_token, Kind::Refresh, 1001).unwrap().id, 7);
        // wrong kind, wrong key, altered token, expired
        assert_eq!(decode(SECRET, &pair.refresh_token, Kind::Access, 1001), Err("token invalid"));
        assert_eq!(decode("another-secret-key-of-32-characters", &pair.access_token, Kind::Access, 1001), Err("token invalid"));
        let forged = pair.access_token.replacen(".eyJ", ".eyK", 1);
        assert_eq!(decode(SECRET, &forged, Kind::Access, 1001), Err("token invalid"));
        assert_eq!(decode(SECRET, "nothing", Kind::Access, 1001), Err("token invalid"));
        assert_eq!(decode(SECRET, &pair.access_token, Kind::Access, pair.access_token_expires_at), Err("token expired"));
    }

    // Ended by any later session, however soon after the token: no clock is compared.
    #[test]
    fn a_token_of_an_earlier_session_is_ended() {
        let claims = decode(SECRET, &pair(SECRET, 7, 2, &[], 3, 1000).refresh_token, Kind::Refresh, 1000).unwrap();
        assert_eq!(ended(&claims, 3), None);
        assert_eq!(ended(&claims, 4), Some("session ended: log in again"));
    }
}
