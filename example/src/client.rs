// Clients of other services, each made once and shared by every route and job: one connection pool for the program's life.

use std::time::Duration;

use electron::tokio::sync::OnceCell;

// A webhook that does not answer in time is given up: the route waits for it.
const WEBHOOK_TIMEOUT_SEC: u64 = 5;

static WEBHOOK: OnceCell<reqwest::Client> = OnceCell::const_new();

// POSTs `body` (JSON) to `url` with `key` as its bearer token; a status other than 2xx is a failure.
pub async fn webhook_post(url: &str, key: &str, body: String) -> Result<(), String> {
    let client = WEBHOOK.get_or_try_init(|| async { reqwest::Client::builder().timeout(Duration::from_secs(WEBHOOK_TIMEOUT_SEC)).build() }).await.map_err(|error| error.to_string())?;
    let answer = client.post(url).bearer_auth(key).header("content-type", "application/json").body(body).send().await.map_err(|error| error.to_string())?;
    answer.error_for_status().map(drop).map_err(|error| error.to_string())
}
