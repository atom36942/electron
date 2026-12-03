// Login tokens: a pair, signed with `config_token_secret_key` (JWT, HS256). Nothing is stored: a
// token proves itself by its signature.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::constant::{ACCESS_TOKEN_EXPIRE_SEC, REFRESH_TOKEN_EXPIRE_SEC};

// {"alg":"HS256","typ":"JWT"}
const HEAD: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9";

// What a token says. The access token is sent with every request; the refresh token only to get
// a new pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claims {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub role: i16,
    pub permissions: Vec<i32>,
    pub iat: u64,
    pub exp: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Access,
    Refresh,
}

// What login, signup and refresh answer.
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

pub fn pair(secret: &str, id: i64, role: i16, permissions: &[i32], now: u64) -> Pair {
    let make = |kind, exp| encode(secret, &Claims { id, kind, role, permissions: permissions.to_vec(), iat: now, exp });
    let (access_token_expires_at, refresh_token_expires_at) = (now + ACCESS_TOKEN_EXPIRE_SEC, now + REFRESH_TOKEN_EXPIRE_SEC);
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

// The claims of a token this server signed, of the wanted kind, that has not ended.
pub fn decode(secret: &str, token: &str, kind: Kind, now: u64) -> Result<Claims, &'static str> {
    const INVALID: &str = "token invalid";
    let (signed, signature) = token.rsplit_once('.').ok_or(INVALID)?;
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| INVALID)?;
    let mut signer = signer(secret);
    signer.update(signed.as_bytes());
    // compared in constant time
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

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn a_token_is_read_only_when_signed_here_of_its_kind_and_in_time() {
        let pair = pair(SECRET, 7, 2, &[3, 4], 1000);
        assert_eq!((pair.access_token_expires_at, pair.refresh_token_expires_at), (1000 + ACCESS_TOKEN_EXPIRE_SEC, 1000 + REFRESH_TOKEN_EXPIRE_SEC));
        let claims = decode(SECRET, &pair.access_token, Kind::Access, 1001).unwrap();
        assert_eq!((claims.id, claims.role, claims.permissions.as_slice(), claims.iat), (7, 2, [3, 4].as_slice(), 1000));
        assert_eq!(decode(SECRET, &pair.refresh_token, Kind::Refresh, 1001).unwrap().id, 7);
        // the other kind, another key, a changed token, after its end
        assert_eq!(decode(SECRET, &pair.refresh_token, Kind::Access, 1001), Err("token invalid"));
        assert_eq!(decode("another-secret-key-of-32-characters", &pair.access_token, Kind::Access, 1001), Err("token invalid"));
        let forged = pair.access_token.replacen(".eyJ", ".eyK", 1);
        assert_eq!(decode(SECRET, &forged, Kind::Access, 1001), Err("token invalid"));
        assert_eq!(decode(SECRET, "nothing", Kind::Access, 1001), Err("token invalid"));
        assert_eq!(decode(SECRET, &pair.access_token, Kind::Access, pair.access_token_expires_at), Err("token expired"));
    }
}
