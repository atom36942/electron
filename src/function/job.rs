// A project's jobs: work its program registered (`electron::Project::job`) to run by itself, when
// the server listens and then every so many seconds. Each job is one task that runs it and then
// waits, so a server never runs the same job twice at once; a run that takes longer than its
// pause only delays the next. Of several servers on one database one runs a job at a time: a run
// first takes the job's lock in Postgres, without waiting for it, and a server that does not get
// it skips that run. A run that fails or crashes is printed, and the next still happens.
// Jobs do not run on a read replica: they are started only where the database can be written.

use std::time::Duration;

use futures_util::FutureExt;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::constant::JOB_LOCK_CLASS;
use crate::project::{Job, JobHandler};
use crate::App;

// The jobs that run, to be stopped with the server.
pub struct Jobs {
    asked: watch::Sender<bool>,
    running: Vec<(String, JoinHandle<()>)>,
}

pub fn start(app: &App, jobs: Vec<(String, u64, JobHandler)>) -> Jobs {
    let (asked, _) = watch::channel(false);
    let running = jobs
        .into_iter()
        .map(|(name, every_sec, handler)| {
            let (app, mut stop, job) = (app.clone(), asked.subscribe(), name.clone());
            let task = tokio::spawn(async move {
                let mut timer = tokio::time::interval(Duration::from_secs(every_sec));
                timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                // the server was asked to stop: no new run starts (the one in progress has ended)
                while !*stop.borrow() {
                    tokio::select! {
                        _ = timer.tick() => {
                            if let Err(error) = run(&app, &job, &handler).await {
                                eprintln!("electron: job {job}: {error}");
                            }
                        }
                        _ = stop.changed() => {}
                    }
                }
            });
            (name, task)
        })
        .collect();
    Jobs { asked, running }
}

impl Jobs {
    // The server was asked to stop: no job starts a new run.
    pub fn stop(&self) {
        let _ = self.asked.send(true);
    }

    // A run in progress may finish until `until`; one that still runs then ends with the process.
    pub async fn finish(self, until: Instant) {
        for (name, mut task) in self.running {
            if tokio::time::timeout_at(until, &mut task).await.is_err() {
                eprintln!("electron: job {name}: still running as the server stops, and ended with it");
            }
        }
    }
}

// One run. The lock is the session's, so it is held and released on one connection, kept for
// the run; the job's own work takes its connections as a route does.
async fn run(app: &App, name: &str, handler: &JobHandler) -> Result<(), String> {
    let lock = app.pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    let is_held: bool = lock.query_one("SELECT pg_try_advisory_lock($1, hashtext($2))", &[&JOB_LOCK_CLASS, &name]).await.map_err(|error| error.to_string())?.get(0);
    // another server is running it
    if !is_held {
        return Ok(());
    }
    let job = Job { app: app.clone(), name: name.to_string() };
    let done = std::panic::AssertUnwindSafe(async { handler(job).await }).catch_unwind().await;
    // a connection that cannot give the lock back is closed, which gives it back too: returned
    // to the pool still holding it, no server would run the job again
    if lock.query_one("SELECT pg_advisory_unlock($1, hashtext($2))", &[&JOB_LOCK_CLASS, &name]).await.is_err() {
        drop(deadpool_postgres::Object::take(lock));
    }
    // a crash is printed by Rust, with its file and line
    done.unwrap_or_else(|_| Err("the run crashed".to_string()))
}
