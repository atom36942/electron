// Jobs (`electron guide code`): Electron's own (`src/job/`) and a project's (`Project::job`), each run as `settings.json`'s
// `job.<name>.schedule` says in `server.timezone`, by hand through POST /admin/job-run, never on a read-only database.
// A run: the job's advisory lock (one run at a time, any server), then a job_run row; a scheduled run's row is unique by
// (job, slot), so of several servers waking on one minute only the first runs it. Ok or error recorded on that row.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::FutureExt;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::constant::{JOB_LATE_SEC_MAX, MINUTE_SEC, JOB_READ_RUNS, JOB_EVERY_HOUR, JOB_EVERY_MINUTE, JOB_LOCK_CLASS, JOB_MESSAGE_LENGTH_MAX, JOB_MONTH_DAY_MAX, JOB_RUN_SEC_MAX, JOB_SCHEDULE_OFF, JOB_STARTED_BY_MANUAL, JOB_STARTED_BY_SCHEDULE, JOB_STATUS_ERROR, JOB_STATUS_OK, JOB_STATUS_RUNNING, JOB_WEEKDAY};
use crate::project::{Held, JobHandler, Run};
use crate::router::response::Failure;
use axum::http::StatusCode;
use crate::App;

#[derive(Clone, Debug, PartialEq)]
pub enum Schedule {
    Off,
    EveryMinute(u32),
    EveryHour(u32),
    Daily(u32, u32),
    // ISO weekdays 1 (mon) to 7 (sun)
    Weekly(Vec<u32>, u32, u32),
    Monthly(u32, u32, u32),
}

// the local time of one minute in `job_timezone`
pub struct Local {
    pub day: u32,
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
}

pub const SCHEDULE_FORMS: &str = "off, every <1|2|3|4|5|6|10|12|15|20|30>m, every <1|2|3|4|6|8|12>h, daily HH:MM, weekly <mon,...,sun> HH:MM, monthly <1-28> HH:MM";

impl Schedule {
    pub fn read(text: &str) -> Result<Schedule, String> {
        let refused = || format!("'{text}' is no schedule: {SCHEDULE_FORMS}");
        let words: Vec<&str> = text.split(' ').collect();
        let time = |word: &str| -> Option<(u32, u32)> {
            let (hour, minute) = word.split_once(':')?;
            (hour.len() == 2 && minute.len() == 2).then_some(())?;
            let (hour, minute) = (hour.parse::<u32>().ok()?, minute.parse::<u32>().ok()?);
            (hour < 24 && minute < 60).then_some((hour, minute))
        };
        let number = |word: &str| word.parse::<u32>().ok().filter(|value| value.to_string() == word);
        let schedule = match words.as_slice() {
            [off] if *off == JOB_SCHEDULE_OFF => Some(Schedule::Off),
            ["every", every] => match (every.strip_suffix('m'), every.strip_suffix('h')) {
                (Some(count), _) => number(count).filter(|count| JOB_EVERY_MINUTE.contains(count)).map(Schedule::EveryMinute),
                (_, Some(count)) => number(count).filter(|count| JOB_EVERY_HOUR.contains(count)).map(Schedule::EveryHour),
                _ => None,
            },
            ["daily", at] => time(at).map(|(hour, minute)| Schedule::Daily(hour, minute)),
            ["weekly", days, at] => {
                let days: Option<Vec<u32>> = days.split(',').map(|day| JOB_WEEKDAY.iter().position(|known| known == &day).map(|index| index as u32 + 1)).collect();
                let days = days.filter(|days| days.iter().enumerate().all(|(position, day)| !days[..position].contains(day)));
                days.zip(time(at)).map(|(days, (hour, minute))| Schedule::Weekly(days, hour, minute))
            }
            ["monthly", day, at] => number(day).filter(|day| (1..=JOB_MONTH_DAY_MAX).contains(day)).zip(time(at)).map(|(day, (hour, minute))| Schedule::Monthly(day, hour, minute)),
            _ => None,
        };
        schedule.ok_or_else(refused)
    }

    pub fn is_due(&self, at: &Local) -> bool {
        match self {
            Schedule::Off => false,
            Schedule::EveryMinute(count) => at.minute.is_multiple_of(*count),
            Schedule::EveryHour(count) => at.minute == 0 && at.hour.is_multiple_of(*count),
            Schedule::Daily(hour, minute) => (at.hour, at.minute) == (*hour, *minute),
            Schedule::Weekly(days, hour, minute) => days.contains(&at.weekday) && (at.hour, at.minute) == (*hour, *minute),
            Schedule::Monthly(day, hour, minute) => (at.day, at.hour, at.minute) == (*day, *hour, *minute),
        }
    }
}

pub struct Registered {
    pub name: String,
    // as written in settings.json
    pub schedule_text: String,
    pub schedule: Schedule,
    // its values, as read at start (`()` for Electron's)
    pub value: Held,
    pub handler: JobHandler,
}

// every job of this server; runs spawned here (scheduled and by hand), for the stop to wait on
pub struct Registry {
    pub timezone: String,
    pub job: Vec<Registered>,
    running: Mutex<Vec<(String, JoinHandle<()>)>>,
    // the server stops: no run starts, by schedule or by hand
    is_stopped: AtomicBool,
}

impl Registry {
    pub fn new(timezone: String, job: Vec<Registered>) -> Registry {
        Registry { timezone, job, running: Mutex::new(Vec::new()), is_stopped: AtomicBool::new(false) }
    }

    fn is_running(&self, name: &str) -> bool {
        let mut running = self.running.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        running.retain(|(_, task)| !task.is_finished());
        running.iter().any(|(running, _)| running == name)
    }

    fn add(&self, name: &str, task: JoinHandle<()>) {
        self.running.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((name.to_string(), task));
    }

    fn take(&self) -> Vec<(String, JoinHandle<()>)> {
        std::mem::take(&mut *self.running.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

// the job's lock held on its own connection, and its job_run row
pub struct Begun {
    lock: deadpool_postgres::Object,
    pub id: i64,
}

// None: it runs now (here or on another server), or another server took this slot
pub async fn begin(app: &App, name: &str, slot: Option<f64>, by: Option<i64>) -> Result<Option<Begun>, String> {
    let lock = app.pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    let is_held: bool = lock.query_one("SELECT pg_try_advisory_lock($1, hashtext($2))", &[&JOB_LOCK_CLASS, &name]).await.map_err(|error| crate::postgres::described(&error))?.get(0);
    if !is_held {
        return Ok(None);
    }
    let started_by = if slot.is_some() { JOB_STARTED_BY_SCHEDULE } else { JOB_STARTED_BY_MANUAL };
    // server: this server's address as Postgres sees it
    let row = lock.query_opt("INSERT INTO job_run (created_by_id, job, slot, started_by, server, status) VALUES ($1, $2, to_timestamp($3), $4, host(inet_client_addr()), $5) ON CONFLICT (job, slot) DO NOTHING RETURNING id", &[&by, &name, &slot, &started_by, &JOB_STATUS_RUNNING]).await;
    match row {
        Ok(Some(row)) => Ok(Some(Begun { lock, id: row.get(0) })),
        Ok(None) => {
            unlock(lock, name).await;
            Ok(None)
        }
        Err(error) => {
            unlock(lock, name).await;
            Err(crate::postgres::described(&error))
        }
    }
}

// can't unlock: close the connection, which releases it; back in the pool still holding it, no server would run the job again
async fn unlock(lock: deadpool_postgres::Object, name: &str) {
    if lock.query_one("SELECT pg_advisory_unlock($1, hashtext($2))", &[&JOB_LOCK_CLASS, &name]).await.is_err() {
        drop(deadpool_postgres::Object::take(lock));
    }
}

// At start: a run left at status running by a server that stopped mid-run (killed, or past the stop's wait) is closed as an
// error, once its job's lock is free (no server runs it). The lock is held only for this statement.
pub async fn stuck_close(pool: &deadpool_postgres::Pool) -> Result<u64, String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    let statement = "WITH stuck AS MATERIALIZED (SELECT DISTINCT job FROM job_run WHERE status = $2), free AS MATERIALIZED (SELECT job FROM stuck WHERE pg_try_advisory_xact_lock($1, hashtext(job))) \
         UPDATE job_run SET status = $3, finished_at = now(), message = $4 WHERE status = $2 AND job IN (SELECT job FROM free)";
    client.execute(statement, &[&JOB_LOCK_CLASS, &JOB_STATUS_RUNNING, &JOB_STATUS_ERROR, &"its server stopped before the run ended"]).await.map_err(|error| format!("job runs cannot be closed: {}", crate::postgres::described(&error)))
}

// runs it in its own task, recorded on its row; the stop waits on it
pub fn finish(app: &App, registered: &Registered, begun: Begun) {
    let (name, handler, value) = (registered.name.as_str(), registered.handler.clone(), registered.value.clone());
    let (app_run, job) = (app.clone(), name.to_string());
    let task = tokio::spawn(async move {
        let Begun { lock, id } = begun;
        let run = Run { app: app_run.clone(), name: job.clone(), value, ends: Instant::now() + Duration::from_secs(JOB_RUN_SEC_MAX) };
        // Rust prints a panic with file and line
        let done = bounded(std::panic::AssertUnwindSafe(async { handler(run).await }).catch_unwind(), Duration::from_secs(JOB_RUN_SEC_MAX)).await;
        let (status, message) = match &done {
            Ok(message) => (JOB_STATUS_OK, message.clone()),
            Err(error) => {
                eprintln!("electron: job {job}: {error}");
                (JOB_STATUS_ERROR, error.clone())
            }
        };
        let message: String = message.chars().take(JOB_MESSAGE_LENGTH_MAX).collect();
        if let Err(error) = lock.execute("UPDATE job_run SET finished_at = now(), status = $2, message = NULLIF($3, '') WHERE id = $1", &[&id, &status, &message]).await {
            eprintln!("electron: job {job}: run {id} could not be recorded: {}", crate::postgres::described(&error));
        }
        unlock(lock, &job).await;
    });
    app.job.add(name, task);
}

// the run, or an error once it crashed or ran past `limit` (then dropped: a connection it holds is cancelled and closed, `project::Postgres`)
async fn bounded(run: impl std::future::Future<Output = Result<Result<String, String>, Box<dyn std::any::Any + Send>>>, limit: Duration) -> Result<String, String> {
    match tokio::time::timeout(limit, run).await {
        Ok(Ok(done)) => done,
        Ok(Err(_)) => Err("the run crashed".to_string()),
        Err(_) => Err(format!("ran past {} sec: a job must end; continuous work belongs in a service of its own", limit.as_secs())),
    }
}

// POST /admin/job-run: begun now, by the caller; the answer does not wait for the run (its row says how it went)
// `allowed`: a project's check, asked once the job is known (its refusals first)
pub async fn run_now(app: &App, name: &str, by: i64, allowed: &crate::function::statement::Allowed) -> Result<i64, Failure> {
    if app.config.is_read_only {
        return Err(crate::router::response::read_only());
    }
    if app.job.is_stopped.load(Ordering::Acquire) {
        return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "the server is stopping: no job run starts"));
    }
    let Some(registered) = app.job.job.iter().find(|registered| registered.name == name) else {
        return Err(Failure::new(StatusCode::BAD_REQUEST, format!("'{name}' is no job: {}", app.job.job.iter().map(|registered| registered.name.as_str()).collect::<Vec<_>>().join(", "))));
    };
    allowed.ask().await?;
    match begin(app, name, None, Some(by)).await.map_err(|error| Failure::new(StatusCode::INTERNAL_SERVER_ERROR, error))? {
        Some(begun) => {
            let id = begun.id;
            finish(app, registered, begun);
            Ok(id)
        }
        None => Err(Failure::new(StatusCode::CONFLICT, format!("job '{name}' is running: one run at a time"))),
    }
}

// GET /admin/job-read: the zone, each job's schedule and its last runs, newest first
pub async fn read(app: &App) -> Result<serde_json::Value, Failure> {
    let client = app.pool.get().await.map_err(|error| Failure::unreachable("job runs", error))?;
    let names: Vec<&str> = app.job.job.iter().map(|registered| registered.name.as_str()).collect();
    let statement = format!("SELECT job, jsonb_agg(to_jsonb(r) - 'job' - 'n' ORDER BY r.id DESC)::text FROM (SELECT *, row_number() OVER (PARTITION BY job ORDER BY id DESC) AS n FROM job_run WHERE job = ANY($1)) r WHERE n <= {JOB_READ_RUNS} GROUP BY job");
    let rows = client.query(&statement, &[&names]).await.map_err(|error| crate::router::response::refused("job runs", &error))?;
    let job: Vec<serde_json::Value> = app.job.job.iter().map(|registered| {
        let runs: serde_json::Value = rows.iter().find(|row| row.get::<_, &str>(0) == registered.name).and_then(|row| serde_json::from_str(row.get(1)).ok()).unwrap_or_else(|| serde_json::json!([]));
        serde_json::json!({"name": registered.name, "schedule": registered.schedule_text, "run": runs})
    }).collect();
    Ok(serde_json::json!({"timezone": app.job.timezone, "is_on": !app.config.is_read_only, "job": job}))
}

pub struct Jobs {
    asked: watch::Sender<bool>,
    scheduler: Option<JoinHandle<()>>,
}

// the scheduler: once a minute, just after it starts (this server's clock), each job due in that minute. A minute reached late
// (a slow `due`) is still handled, in order; one later than JOB_LATE_SEC_MAX (the machine slept) is skipped.
pub fn start(app: &App, is_on: bool) -> Jobs {
    let (asked, mut stop) = watch::channel(false);
    if !is_on || app.job.job.iter().all(|registered| registered.schedule == Schedule::Off) {
        return Jobs { asked, scheduler: None };
    }
    let app = app.clone();
    let scheduler = tokio::spawn(async move {
        let now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let mut slot = now().as_secs() / MINUTE_SEC * MINUTE_SEC + MINUTE_SEC;
        while !*stop.borrow() {
            let at = now();
            if at.as_secs() > slot + JOB_LATE_SEC_MAX {
                slot = at.as_secs() / MINUTE_SEC * MINUTE_SEC + MINUTE_SEC;
                continue;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(slot).saturating_sub(at)) => {
                    due(&app, slot, &stop).await;
                    slot += MINUTE_SEC;
                }
                _ = stop.changed() => {}
            }
        }
    });
    Jobs { asked, scheduler: Some(scheduler) }
}

async fn due(app: &App, slot: u64, stop: &watch::Receiver<bool>) {
    let slot = slot as f64;
    let local = async {
        let client = app.pool.get().await.map_err(|error| error.to_string())?;
        let row = client.query_one("SELECT extract(day FROM t)::int, extract(isodow FROM t)::int, extract(hour FROM t)::int, extract(minute FROM t)::int FROM (SELECT to_timestamp($1) AT TIME ZONE $2 AS t) local", &[&slot, &app.job.timezone]).await.map_err(|error| crate::postgres::described(&error))?;
        let part = |index: usize| u32::try_from(row.get::<_, i32>(index)).unwrap_or_default();
        Ok::<Local, String>(Local { day: part(0), weekday: part(1), hour: part(2), minute: part(3) })
    };
    let local = match local.await {
        Ok(local) => local,
        Err(error) => return eprintln!("electron: jobs: the time could not be read: {error}"),
    };
    for registered in app.job.job.iter().filter(|registered| registered.schedule.is_due(&local)) {
        // a stop asked meanwhile: no new run
        if *stop.borrow() {
            return;
        }
        // still running here from an earlier minute: this one is skipped, as on any server holding the lock
        if app.job.is_running(&registered.name) {
            continue;
        }
        match begin(app, &registered.name, Some(slot), None).await {
            Ok(Some(begun)) => finish(app, registered, begun),
            Ok(None) => {}
            Err(error) => eprintln!("electron: job {}: {error}", registered.name),
        }
    }
}

impl Jobs {
    pub fn stop(&self, app: &App) {
        app.job.is_stopped.store(true, Ordering::Release);
        let _ = self.asked.send(true);
    }

    // runs may finish until `until`; still running then, they end with the process
    pub async fn finish(self, app: &App, until: Instant) {
        if let Some(scheduler) = self.scheduler {
            let _ = scheduler.await;
        }
        for (name, mut task) in app.job.take() {
            if tokio::time::timeout_at(until, &mut task).await.is_err() {
                eprintln!("electron: job {name}: still running as the server stops, and ended with it");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_run_ends_with_its_answer_or_an_error_once_crashed_or_past_its_limit() {
        let limit = Duration::from_millis(20);
        assert_eq!(bounded(async { Ok(Ok("done".to_string())) }, limit).await, Ok("done".to_string()));
        assert_eq!(bounded(async { Ok(Err("bad".to_string())) }, limit).await, Err("bad".to_string()));
        assert_eq!(bounded(async { Err(Box::new(()) as Box<dyn std::any::Any + Send>) }, limit).await, Err("the run crashed".to_string()));
        let endless = std::future::pending::<Result<Result<String, String>, Box<dyn std::any::Any + Send>>>();
        assert_eq!(bounded(endless, limit).await, Err("ran past 0 sec: a job must end; continuous work belongs in a service of its own".to_string()));
    }

    #[test]
    fn a_schedule_is_one_of_its_forms() {
        assert_eq!(Schedule::read("off"), Ok(Schedule::Off));
        assert_eq!(Schedule::read("every 15m"), Ok(Schedule::EveryMinute(15)));
        assert_eq!(Schedule::read("every 6h"), Ok(Schedule::EveryHour(6)));
        assert_eq!(Schedule::read("daily 02:00"), Ok(Schedule::Daily(2, 0)));
        assert_eq!(Schedule::read("weekly mon,thu 23:59"), Ok(Schedule::Weekly(vec![1, 4], 23, 59)));
        assert_eq!(Schedule::read("monthly 28 00:30"), Ok(Schedule::Monthly(28, 0, 30)));
        for wrong in ["", "Off", "every 7m", "every 5h", "every 0m", "every 015m", "every 15", "daily 2:00", "daily 24:00", "daily 02:60", "weekly mon,mon 02:00", "weekly monday 02:00", "monthly 29 02:00", "monthly 0 02:00", "daily  02:00", "daily 02:00 ", "hourly", "every 5м", "every м"] {
            assert_eq!(Schedule::read(wrong), Err(format!("'{wrong}' is no schedule: {SCHEDULE_FORMS}")), "{wrong}");
        }
    }

    #[test]
    fn a_schedule_is_due_on_its_minutes() {
        let at = |day, weekday, hour, minute| Local { day, weekday, hour, minute };
        assert!(Schedule::EveryMinute(15).is_due(&at(1, 1, 7, 45)) && !Schedule::EveryMinute(15).is_due(&at(1, 1, 7, 46)));
        assert!(Schedule::EveryHour(6).is_due(&at(1, 1, 18, 0)) && !Schedule::EveryHour(6).is_due(&at(1, 1, 18, 1)) && !Schedule::EveryHour(6).is_due(&at(1, 1, 19, 0)));
        assert!(Schedule::Daily(2, 0).is_due(&at(9, 3, 2, 0)) && !Schedule::Daily(2, 0).is_due(&at(9, 3, 14, 0)));
        assert!(Schedule::Weekly(vec![1, 4], 2, 0).is_due(&at(9, 4, 2, 0)) && !Schedule::Weekly(vec![1, 4], 2, 0).is_due(&at(9, 5, 2, 0)));
        assert!(Schedule::Monthly(1, 2, 0).is_due(&at(1, 6, 2, 0)) && !Schedule::Monthly(1, 2, 0).is_due(&at(2, 6, 2, 0)));
        assert!(!Schedule::Off.is_due(&at(1, 1, 0, 0)));
    }
}
