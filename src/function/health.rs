// `GET /health`: one answer for every caller, made by one check in the background every HEALTH_CHECK_EVERY_SEC, so a call
// never waits on a database and any number of probes cost one check. The check: Postgres `SELECT 1` on its own pool of one
// connection (a pool busy to its last connection must not look down), and Redis when a route keeps its cache or rate limit
// there (`redis::Redis::check`: a write, so a full Redis shows too), together, bounded as a whole by HEALTH_CHECK_TIMEOUT_SEC.
// So an answer describes a check ended at most HEALTH_CHECK_EVERY_SEC + HEALTH_CHECK_TIMEOUT_SEC ago; none ended for
// HEALTH_LATE_SEC (the checking stopped): 503. A change of state is printed once, not per call.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use deadpool_postgres::Pool;

use crate::constant::{HEALTH_CHECK_EVERY_SEC, HEALTH_CHECK_TIMEOUT_SEC, HEALTH_LATE_SEC};
use crate::App;

// the message a caller gets, and what is printed
type Checked = Result<(), (&'static str, String)>;

const POSTGRES_UNREACHABLE: &str = "postgres cannot be reached";

pub struct Health {
    pool: Pool,
    // when the last check ended, and what it found
    last: Mutex<(Instant, Result<(), &'static str>)>,
}

impl Health {
    // as found at the start, which reached Postgres and Redis before serving
    pub fn new(pool: Pool) -> Health {
        Health { pool, last: Mutex::new((Instant::now(), Ok(()))) }
    }

    pub fn answer(&self, now: Instant) -> Result<(), String> {
        let (at, found) = *self.last.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if now.saturating_duration_since(at) > Duration::from_secs(HEALTH_LATE_SEC) {
            return Err(format!("the health check has not ended for {HEALTH_LATE_SEC} seconds"));
        }
        found.map_err(str::to_string)
    }

    fn keep(&self, checked: Checked, now: Instant) {
        let mut last = self.last.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match (&last.1, &checked) {
            (Ok(()), Err((_, error))) => eprintln!("electron: health: {error}"),
            (Err(was), Err((message, error))) if was != message => eprintln!("electron: health: {error}"),
            (Err(_), Ok(())) => eprintln!("electron: health: postgres and redis answer again"),
            _ => {}
        }
        *last = (now, checked.map_err(|(message, _)| message));
    }
}

// ended by the caller when serving ends
pub fn start(app: App) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(HEALTH_CHECK_EVERY_SEC));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            timer.tick().await;
            let checked = check(&app).await;
            app.health.keep(checked, Instant::now());
        }
    })
}

async fn check(app: &App) -> Checked {
    let until = tokio::time::Instant::now() + Duration::from_secs(HEALTH_CHECK_TIMEOUT_SEC);
    let late = || format!("no answer within {HEALTH_CHECK_TIMEOUT_SEC} seconds");
    let redis = async {
        match &app.redis {
            None => Ok(()),
            Some(redis) => tokio::time::timeout_at(until, redis.check()).await.unwrap_or_else(|_| Err(("redis cannot be reached", format!("redis cannot be reached: {}", late())))),
        }
    };
    let (postgres, redis) = tokio::join!(postgres(&app.health.pool, until, late), redis);
    postgres.and(redis)
}

async fn postgres(pool: &Pool, until: tokio::time::Instant, late: impl Fn() -> String) -> Checked {
    let unreachable = |error: String| Err((POSTGRES_UNREACHABLE, format!("{POSTGRES_UNREACHABLE}: {error}")));
    let client = match tokio::time::timeout_at(until, pool.get()).await {
        Ok(Ok(client)) => client,
        Ok(Err(error)) => return unreachable(error.to_string()),
        Err(_) => return unreachable(late()),
    };
    // simple query: one trip, no prepare
    match tokio::time::timeout_at(until, client.simple_query("SELECT 1")).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => unreachable(crate::postgres::described(&error)),
        Err(_) => {
            // its answer may still come: the connection is closed, never handed to the next check
            drop(deadpool_postgres::Object::take(client));
            unreachable(late())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health() -> Health {
        let manager = deadpool_postgres::Manager::new(tokio_postgres::Config::new(), tokio_postgres::NoTls);
        Health::new(Pool::builder(manager).max_size(1).build().unwrap())
    }

    // the last check's word until another ends; none for HEALTH_LATE_SEC: refused, whatever it said
    #[test]
    fn a_call_reads_the_last_check() {
        let health = health();
        let start = Instant::now();
        assert_eq!(health.answer(start), Ok(()));
        health.keep(Err(("redis is full", "redis is full: OOM".to_string())), start);
        assert_eq!(health.answer(start), Err("redis is full".to_string()));
        health.keep(Ok(()), start);
        let late = start + Duration::from_secs(HEALTH_LATE_SEC + 1);
        assert_eq!(health.answer(start + Duration::from_secs(HEALTH_LATE_SEC)), Ok(()));
        assert_eq!(health.answer(late), Err(format!("the health check has not ended for {HEALTH_LATE_SEC} seconds")));
    }
}
