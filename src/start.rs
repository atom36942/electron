// The start of the server, and only that: what a program asks for with `Project::start`.

use std::sync::Arc;

use crate::function::{self, access, buffer, cache, log, monitor, object, page, pgweb, read, users};
use crate::postgres::migrate;
use crate::project::Project;
use crate::router::{self, middleware, openapi, response};
use crate::command::{self, say, stop, Word};
use crate::{constant, load, postgres, App, AppState};

// The whole start, in the order of AGENTS.md "Startup"; it returns when the server has stopped.
// `electron test` runs the same start on a database of its own (`test.rs`).
pub async fn run(project: Project) {
    // `electron` serves; `electron schema-plan` shows what a start would change in the database and
    // ends; `electron core` prints the three files every project inherits and ends; `electron guide` prints
    // how a project is built on this version, by topic (`guide.rs`), and ends; `electron format` lays
    // out the folder's three files (`format.rs`), or with `--check` only fails when one is not, and ends;
    // `electron new <folder>` makes a project of files only there (`new.rs`) and ends; `electron
    // migrate` moves the folder's `access.json` into its `api.json` (`migrate.rs`) and ends.
    // With `--json` a start, a plan, `format` and `migrate` answer one JSON object on stdout (`command.rs`)
    let is_schema_plan = match command::read() {
        Err(problem) => stop(&[problem]),
        Ok(Word::Serve) => false,
        Ok(Word::SchemaPlan) => true,
        Ok(Word::Core(word)) => match command::core(word.as_deref()) {
            Ok(text) => {
                println!("{text}");
                return;
            }
            Err(problem) => stop(&[problem]),
        },
        Ok(Word::Guide(topic)) => match crate::guide::text(topic.as_deref()) {
            Ok(text) => {
                println!("{text}");
                return;
            }
            Err(problem) => stop(&[problem]),
        },
        Ok(Word::Format { is_check }) => {
            format(is_check);
            return;
        }
        Ok(Word::Test) => std::process::exit(crate::test::run(project).await),
        Ok(Word::New { folder, postgres_url }) => {
            new(&folder, postgres_url.as_deref());
            return;
        }
        Ok(Word::Migrate) => {
            migrate_access();
            return;
        }
    };
    let read = read(project).unwrap_or_else(|errors| stop(&errors));
    let (pool, health) = connect(&read.loaded.config).await.unwrap_or_else(|errors| stop(&errors));
    if is_schema_plan {
        plan(&pool, &read.loaded.postgres_schema).await;
        return;
    }
    let port = port_read();
    let ready = prepare(read, pool, health, port).await.unwrap_or_else(|errors| stop(&errors));
    let listener = match tokio::net::TcpListener::bind((constant::BIND_ADDRESS, port)).await {
        Ok(listener) => listener,
        Err(error) => stop(&[format!("port {port} cannot be opened: {error}")]),
    };
    say(&format!("listening on port {port}"));
    if command::is_json() {
        command::answer(&serde_json::json!({"ok": true, "port": port}));
    }
    // asked to stop: Ctrl+C, or the host's signal
    serve_until(ready, listener, stop_asked(), true).await;
}

// What step 1 reads: the program's declarations, the settings and the three files, the static files.
pub struct Read {
    pub loaded: load::Loaded,
    registered: Vec<(String, crate::project::Handler)>,
    job: Vec<(String, u64, crate::project::JobHandler)>,
    functions: Vec<(&'static str, crate::project::Handler)>,
    pages: page::Pages,
}

// 1. What the program declared (its settings, its routes in code and its jobs), the settings and
// the three files, and the static files; each said as it is read.
pub fn read(project: Project) -> Result<Read, Vec<String>> {
    let problems = project.problems();
    if !problems.is_empty() {
        return Err(problems);
    }
    let Project { setting: declared, route: registered, job } = project;
    let code: Vec<String> = registered.iter().map(|(name, _)| name.clone()).collect();
    // Electron's own functions, registered by name as the project's are
    let functions = router::electron();
    let electron_code: Vec<String> = functions.iter().map(|(name, _)| name.to_string()).collect();
    let loaded = load::read(&load::Declared { setting: &declared, code: &code, electron: &electron_code })?;
    // the tunable constants, before anything reads one (the static files below are the first)
    constant::tune(loaded.tuned);
    // the static files: Electron's three pages, packed inside, and the project's folder `static`
    // (in Electron's repo that folder is the packed pages themselves: `load::Folder`)
    const HTML: &str = "text/html; charset=utf-8";
    let electron = vec![(openapi::PAGE_NAME, response::Kept::new(openapi::PAGE, HTML)), (pgweb::PAGE_NAME, response::Kept::new(pgweb::PAGE, HTML)), (monitor::PAGE_NAME, response::Kept::new(monitor::PAGE, HTML))];
    let static_folder = match loaded.folder {
        load::Folder::Project => Some(std::path::Path::new(constant::STATIC_FOLDER)),
        load::Folder::Electron => None,
    };
    let pages = page::read(static_folder, electron)?;
    let config = &loaded.config;
    if config.config_root_page != constant::ROOT_PAGE_NONE && !pages.name.contains(&config.config_root_page) {
        return Err(vec![format!("'config_root_page' must be {} or a page ({}); got '{}'", constant::ROOT_PAGE_NONE, pages.name.join(", "), config.config_root_page)]);
    }
    match loaded.source {
        load::Source::File => say(&format!("settings read from {}", constant::ENV_FILE)),
        load::Source::Environment => say(&format!("settings read from the environment (no {} file)", constant::ENV_FILE)),
    }
    if let load::Folder::Electron = loaded.folder {
        say("the root of Electron's repo, its files as packed: run as the empty project");
    }
    // a setting of the project's own is named, never shown
    if !loaded.setting.is_empty() {
        say(&format!("app settings read ({}): {}", loaded.setting.len(), declared.join(", ")));
    }
    say(&format!("config_is_read_only={}", config.config_is_read_only));
    say(&format!("{} read (tables: {})", constant::SCHEMA_FILE, loaded.postgres_schema.table.len()));
    say(&format!("{} read (routes: {}; with access: {})", constant::API_FILE, loaded.api.len(), loaded.access.len()));
    say(&format!("{} read (keys: {})", constant::META_FILE, loaded.meta.len()));
    say(&format!("config_signup_role={}", config.config_signup_role));
    say(&format!("config_is_behind_proxy={}", config.config_is_behind_proxy));
    say(&format!("config_cors_origin={}", config.config_cors_origin));
    // a constant is said only when it is not its default
    loaded.tuned_changed.iter().for_each(|changed| say(changed));
    Ok(Read { loaded, registered, job, functions, pages })
}

// 2. Postgres: the pool, asked once, and the pool of `GET /health` apart from it.
pub async fn connect(config: &crate::config::Config) -> Result<(deadpool_postgres::Pool, deadpool_postgres::Pool), Vec<String>> {
    let pool = postgres::pool_create(&config.config_postgres_url, config.config_is_read_only, constant::tuned().postgres_pool_size_max, true).map_err(|error| vec![format!("'config_postgres_url' is {error}")])?;
    postgres::ping(&pool).await.map_err(|error| vec![error])?;
    let health = postgres::pool_create(&config.config_postgres_url, config.config_is_read_only, constant::POSTGRES_HEALTH_POOL_SIZE, true).map_err(|error| vec![format!("'config_postgres_url' is {error}")])?;
    say("postgres connected");
    Ok((pool, health))
}

// `electron schema-plan`: what a start would change in the database, applying nothing.
async fn plan(pool: &deadpool_postgres::Pool, postgres_schema: &crate::postgres::schema::Schema) {
    let (changed, statements) = match migrate::preview(pool, postgres_schema).await {
        Ok(plan) => plan,
        Err(errors) => stop(&errors),
    };
    // the file's own SQL is no change of the plan: it runs at every start, after everything above
    let sql: Vec<(&String, String)> = postgres_schema.sql.iter().map(|(name, statement)| (name, statement.split_whitespace().collect::<Vec<_>>().join(" "))).collect();
    if command::is_json() {
        command::answer(&serde_json::json!({"ok": true, "changes": changed, "statements": statements, "sql": sql.iter().map(|(name, statement)| serde_json::json!({"name": name, "statement": statement})).collect::<Vec<_>>()}));
        return;
    }
    if changed.is_empty() {
        say("schema plan: nothing to change");
    } else {
        say(&format!("schema plan: a start would change {} (nothing is applied now):", changed.len()));
        changed.iter().for_each(|change| println!("  {change}"));
        say("schema plan: the SQL it would run:");
        statements.iter().for_each(|statement| println!("  {statement};"));
    }
    if !sql.is_empty() {
        say(&format!("schema plan: 'sql' of {} runs after that, at every start, in this order (not tried here: a start says what Postgres refuses):", constant::SCHEMA_FILE));
        sql.iter().for_each(|(name, statement)| println!("  {name}: {statement}"));
    }
}

// A server ready to listen: what every request shares, its router, and the jobs to start.
pub struct Ready {
    pub app: App,
    router: axum::Router,
    job: Vec<(String, u64, crate::project::JobHandler)>,
}

// 3 to 5, and what serving needs: the schema, the root user, the routes made ready, the shared
// state with its timers. `port` is the one the server will listen on (PgWeb names it).
pub async fn prepare(read: Read, pool: deadpool_postgres::Pool, health: deadpool_postgres::Pool, port: u16) -> Result<Ready, Vec<String>> {
    let Read { loaded, registered, job, functions, pages } = read;
    let load::Loaded { config, setting, postgres_schema, meta, api, access, route, signup_role, .. } = loaded;
    let page::Pages { page, file, name: page_name } = pages;
    // checked when the settings were read
    let cors = middleware::Cors::read(&config.config_cors_origin).unwrap_or(middleware::Cors::None);
    // 3. the schema: applied, or on a read replica only checked
    if config.config_is_read_only {
        migrate::verify(&pool, &postgres_schema).await?;
        say("postgres schema checked, nothing applied (config_is_read_only=true)");
    } else {
        match migrate::apply(&pool, &postgres_schema).await? {
            changed if changed.is_empty() => say("postgres schema applied, nothing to change"),
            changed => say(&format!("postgres schema applied, changed: {}", changed.join(", "))),
        }
        // 4. the root user
        if postgres_schema.control.is_root_user_set {
            let done = users::root_set(&pool, &config.config_root_user_password, &middleware::permission_ids(&api)).await.map_err(|error| vec![error])?;
            say(&format!("root user {done}"));
        }
    }

    // 5. the routes, Electron's and the project's own: each takes its function, and each
    // statement is read and prepared, so a wrong one stops here
    let route = function::route::prepare(&pool, route, functions.into_iter().map(|(name, handler)| (name.to_string(), handler)).collect(), registered.into_iter().collect()).await?;
    let own = route.iter().filter(|ready| !ready.route.is_core).count();
    if own > 0 {
        say(&format!("the project's own routes are ready: {own}"));
    }

    // 6. serve
    users::prepare();
    let read: std::collections::HashMap<&'static str, read::Tables> = access::ROUTE.iter().filter(|route| route.is_engine_read()).map(|route| (route.key, access::read_tables(&access, &postgres_schema, route.key))).collect();
    let write = object::writables(&access, &postgres_schema);
    // what Electron says itself, then `meta.json` whole: the labels and the project's own keys
    let mut said = serde_json::Map::new();
    said.insert("version".to_string(), env!("CARGO_PKG_VERSION").into());
    said.insert("signup_role".to_string(), serde_json::json!(signup_role));
    said.insert("permission".to_string(), middleware::permission_names(&api));
    said.insert("meta".to_string(), serde_json::Value::Object(meta));
    let info = response::Kept::new(serde_json::json!({"status": constant::RESPONSE_STATUS_OK, "message": said}).to_string(), "application/json");
    let users = access::Users::new(&access, &postgres_schema);
    // the two users updates take the columns their entries' access allows: listed with them
    let open: [(&str, &[router::input::Taken]); 2] = [(access::MY_PROFILE_UPDATE, &users.my_update), (access::ADMIN_USER_UPDATE, &users.admin_update)];
    let openapi = response::Kept::new(openapi::document(&route.iter().map(|ready| &*ready.route).collect::<Vec<_>>(), &api, &openapi::tables(&read, &write), &page_name, &open), "application/json");
    let app: App = Arc::new(AppState { config, setting, job: job.iter().map(|(name, _, _)| name.clone()).collect(), buffer: buffer::Buffer::new(), shared: postgres::Shared::new(pool.clone()), pool, health, pgweb: pgweb::Pgweb::new(port), api, signup_role, openapi, info, page, file, rate_limit_counters: middleware::RateLimitCounters::new(), ended: function::token::Ended::new(), log: log::Buffer::new(), read, users, write, cache: cache::Store::new(constant::CACHE_BYTES_MAX, constant::CACHE_ANSWER_BYTES_MAX), cors, started: std::time::Instant::now(), memory: monitor::MemoryHistory::default() });
    monitor::memory_sample_start(app.clone());
    middleware::ended_cleanup_start(app.clone());
    // the log is written and cleaned only where the database can be written
    if !app.config.config_is_read_only && app.api.values().any(|entry| entry.is_log) {
        log::flush_start(app.clone());
        log::retention_start(app.clone());
    }
    app.shared.warm().await;
    // rows are written later only where the database can be written
    if !app.config.config_is_read_only {
        buffer::flush_start(app.clone());
    }
    let router = router::create(app.clone(), route);
    Ok(Ready { app, router, job })
}

// Serves until `until` ends: the project's jobs too when `is_job` (and the database can be
// written). Then no job starts a new run, requests in progress finish, a run in progress has what
// is left of the same time, and the waiting rows and log lines are written.
pub async fn serve_until(ready: Ready, listener: tokio::net::TcpListener, until: impl std::future::Future<Output = ()>, is_job: bool) {
    let Ready { app, router, job } = ready;
    let jobs = function::job::start(&app, if app.config.config_is_read_only || !is_job { Vec::new() } else { job });
    let asked = serve(listener, router, until, || jobs.stop()).await;
    jobs.finish(asked + std::time::Duration::from_secs(constant::SHUTDOWN_WAIT_SEC)).await;
    if !app.config.config_is_read_only {
        buffer::flush_last(&app.pool, &app.buffer).await;
        log::flush(&app.pool, &app.log).await;
    }
    say("stopped");
}

// `electron format [--check]`: the folder's three files laid out, or with `--check` only named when
// not in layout. With `--json`, each file not in layout under `--check` is a problem of its own.
fn format(is_check: bool) {
    let differ = match crate::format::run(is_check) {
        Ok(differ) => differ,
        Err(problems) => stop(&problems),
    };
    let not_in_layout = format!("not in layout (run 'electron {}')", constant::COMMAND_FORMAT);
    match (command::is_json(), is_check && !differ.is_empty()) {
        (true, true) => {
            command::answer(&command::refused(&differ.iter().map(|file| command::Problem { file: Some(file.to_string()), key: None, message: not_in_layout.clone(), topic: Some(constant::FORMAT_TOPIC.to_string()) }).collect::<Vec<_>>()));
            std::process::exit(1)
        }
        (true, false) => command::answer(&serde_json::json!({"ok": true, "laid_out": if is_check { Vec::new() } else { differ }})),
        (false, true) => stop(&[format!("{not_in_layout}: {}", differ.join(", "))]),
        (false, false) if differ.is_empty() => say("the three files are in layout"),
        (false, false) => say(&format!("laid out: {}", differ.join(", "))),
    }
}

// `electron new`: the files written, named (never what `.env` holds), and the commands that follow.
fn new(folder: &str, postgres_url: Option<&str>) {
    let made = crate::new::run(folder, postgres_url).unwrap_or_else(|problem| stop(&[problem]));
    if command::is_json() {
        command::answer(&serde_json::json!({"ok": true, "folder": made.folder, "files": made.files}));
        return;
    }
    say(&format!("made {}: {}", made.folder, made.files.join(", ")));
    match &made.database {
        Some(database) => say(&format!("{}: config_postgres_url is the local database '{database}', named after the folder (another: '{} <url>'); config_token_secret_key and config_root_user_password generated, read them there", constant::ENV_FILE, constant::COMMAND_NEW_POSTGRES_URL)),
        None => say(&format!("{}: config_postgres_url as given; config_token_secret_key and config_root_user_password generated, read them there", constant::ENV_FILE)),
    }
    say(&format!("next: {}", crate::new::next(&made).join(", then ")));
}

// `electron migrate`: each route moved, said, and the file deleted.
fn migrate_access() {
    let moved = crate::migrate::run(std::path::Path::new(".")).unwrap_or_else(|problems| stop(&problems));
    if command::is_json() {
        command::answer(&serde_json::json!({"ok": true, "moved": moved.iter().map(|moved| serde_json::json!({"route": moved.route, "is_new_entry": moved.is_new_entry})).collect::<Vec<_>>(), "deleted": constant::ACCESS_FILE}));
        return;
    }
    for moved in &moved {
        say(&format!("'{}': access moved into {}, {}", moved.route, constant::API_FILE, if moved.is_new_entry { "in an entry of its own" } else { "beside the keys written" }));
    }
    say(&format!("{} deleted, {} laid out (routes moved: {})", constant::ACCESS_FILE, constant::API_FILE, moved.len()));
    say(&format!("next: electron {}, then electron", constant::COMMAND_SCHEMA_PLAN));
}

// Every connection is served by itself. One that sends no request within CONNECTION_IDLE_SEC is
// closed: a caller that opens connections and says nothing (or says it very slowly) cannot keep
// them, and an idle one does not hold the server open when it is asked to stop. Asked to stop,
// no new connection is taken, the requests in progress finish, and whatever is still open after
// SHUTDOWN_WAIT_SEC is closed.
// `until`: ends when the server is to stop; `asked` is called then, once. Answers when that was.
async fn serve(listener: tokio::net::TcpListener, router: axum::Router, until: impl std::future::Future<Output = ()>, asked: impl FnOnce()) -> tokio::time::Instant {
    use hyper_util::rt::{TokioIo, TokioTimer};
    use tower_service::Service;
    // HTTP/1.1, which is what a browser, a tool and a proxy in front all speak to a server without TLS of its own
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder.timer(TokioTimer::new()).header_read_timeout(std::time::Duration::from_secs(constant::CONNECTION_IDLE_SEC));
    let graceful = hyper_util::server::graceful::GracefulShutdown::new();
    let mut stopping = std::pin::pin!(until);
    loop {
        let (stream, address) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                // no connection can be taken just now (the system's limit): the others go on, and it is tried again
                Err(error) => {
                    eprintln!("electron: a connection could not be taken: {error}");
                    tokio::time::sleep(std::time::Duration::from_millis(constant::ACCEPT_RETRY_MS)).await;
                    continue;
                }
            },
            () = &mut stopping => break,
        };
        // an answer is sent as it is written, not held back to be joined with the next
        let _ = stream.set_nodelay(true);
        let router = router.clone();
        let service = hyper::service::service_fn(move |mut request: hyper::Request<hyper::body::Incoming>| {
            // who connected, for the routes and the middleware that ask (`ConnectInfo`)
            request.extensions_mut().insert(axum::extract::ConnectInfo(address));
            router.clone().call(request.map(axum::body::Body::new))
        });
        let connection = graceful.watch(builder.serve_connection(TokioIo::new(stream), service));
        tokio::spawn(async move {
            let _ = connection.await;
        });
    }
    drop(listener);
    asked();
    let at = tokio::time::Instant::now();
    if tokio::time::timeout(std::time::Duration::from_secs(constant::SHUTDOWN_WAIT_SEC), graceful.shutdown()).await.is_err() {
        eprintln!("electron: connections still open after {} seconds are closed", constant::SHUTDOWN_WAIT_SEC);
    }
    at
}

async fn stop_asked() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("the terminate signal can be listened for");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}

// The host sets PORT (Azure and others do); without it the built-in port is used.
fn port_read() -> u16 {
    match std::env::var(constant::PORT_ENV) {
        Err(_) => constant::PORT,
        Ok(value) => match value.parse() {
            Ok(port) => port,
            Err(_) => stop(&[format!("{} must be a number from 1 to 65535, got '{value}'", constant::PORT_ENV)]),
        },
    }
}
