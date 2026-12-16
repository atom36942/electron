// Server start only: what `Project::start` runs.

use std::sync::Arc;

use crate::function::{self, access, buffer, cache, log, monitor, object, page, read, users};
use crate::postgres::apply;
use crate::project::Project;
use crate::router::{self, middleware, openapi, response};
use crate::command::{self, say, stop, Word};
use crate::{constant, load, postgres, App, AppState};

// order of `docs/internal/startup.md`; returns when stopped. `electron test` runs it on its own database (`test.rs`)
pub async fn run(project: Project) {
    // commands other than serve end after their output: schema-plan, core, guide (`guide.rs`), format [--check] (`format.rs`), new (`new.rs`); pgweb (`pgweb.rs`) when stopped. `--json`: start, plan, format, test, new answer one JSON object on stdout (`command.rs`)
    command::introduce();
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
        Ok(Word::Pgweb { port }) => {
            crate::pgweb::run(port).await;
            return;
        }
    };
    let read = read(project).unwrap_or_else(|errors| stop(&errors));
    let (pool, health) = connect(&read.loaded.config).await.unwrap_or_else(|errors| stop(&errors));
    if is_schema_plan {
        // read-only: a start only checks, so the plan does too
        if read.loaded.config.is_read_only {
            apply::verify(&pool, &read.loaded.postgres_schema).await.unwrap_or_else(|errors| stop(&errors));
            if command::is_json() {
                command::answer(&serde_json::json!({"ok": true, "is_read_only": true, "changes": []}));
            } else {
                say("schema plan: read-only: checked, nothing applied");
            }
        } else {
            plan(&pool, &read.loaded.postgres_schema).await;
        }
        return;
    }
    let port = port_read();
    let ready = prepare(read, pool, health).await.unwrap_or_else(|errors| stop(&errors));
    let listener = match tokio::net::TcpListener::bind((constant::BIND_ADDRESS, port)).await {
        Ok(listener) => listener,
        Err(error) => stop(&[format!("port {port} cannot be opened: {error}")]),
    };
    say(&format!("listening on port {port}"));
    if command::is_json() {
        command::answer(&serde_json::json!({"ok": true, "port": port}));
    }
    // Ctrl+C or the host's signal
    serve_until(ready, listener, stop_asked(), true).await;
}

// step 1's output
pub struct Read {
    pub loaded: load::Loaded,
    registered: Vec<(String, crate::project::Handler)>,
    job: Vec<crate::project::JobHandler>,
    job_statement: Vec<JobStatement>,
    functions: Vec<(&'static str, crate::project::Handler)>,
    pages: page::Pages,
}

// a job in SQL's statement, as its handler runs it: prepared in `prepare`, once its tables exist
struct JobStatement {
    job: String,
    file: String,
    statement: Arc<str>,
}

// 1. declarations (settings, code routes, jobs), settings, three files, static files; each said as read
pub fn read(project: Project) -> Result<Read, Vec<String>> {
    let problems = project.problems();
    if !problems.is_empty() {
        return Err(problems);
    }
    let Project { setting, secret, route: registered, job } = project;
    let code: Vec<String> = registered.iter().map(|(name, _)| name.clone()).collect();
    let functions = router::electron();
    let electron_code: Vec<String> = functions.iter().map(|(name, _)| name.to_string()).collect();
    let own_job: Vec<(String, crate::project::Reader)> = job.iter().map(|(name, reader, _)| (name.clone(), reader.clone())).collect();
    let loaded = load::read(&load::Declared { own: load::Own { setting: &setting, secret: &secret, job: &own_job }, code: &code, electron: &electron_code })?;
    // one handler per `loaded.job`, in its order: a job in SQL runs its statement (values put in, built once here and checked by
    // Postgres in `prepare`), else its function, Electron's or the program's (`problems` refused a project job of an Electron name)
    let mut own_handler: std::collections::HashMap<String, crate::project::JobHandler> = job.into_iter().map(|(name, _, handler)| (name, handler)).collect();
    let mut handler = Vec::new();
    let mut job_statement = Vec::new();
    for scheduled in &loaded.job {
        if let Some(sql) = &scheduled.sql {
            let (file, text) = if sql.is_core {
                (format!("Electron's {}/{}.sql", constant::ROUTE_FOLDER, sql.name), crate::core::job_statement(&sql.name).expect("Electron's job in SQL names a packed statement (load reads only those)").to_string())
            } else {
                let file = format!("{}/{}.sql", constant::ROUTE_FOLDER, sql.name);
                let text = std::fs::read_to_string(&file).map_err(|error| vec![format!("job '{}': '{file}' cannot be read: {error}", scheduled.name)])?;
                (file, text)
            };
            let statement: Arc<str> = function::statement::job_text(&file, &text, &sql.values).map_err(|error| vec![format!("job '{}': {error}", scheduled.name)])?.into();
            job_statement.push(JobStatement { job: scheduled.name.clone(), file, statement: statement.clone() });
            handler.push(Arc::new(move |given: crate::project::Run| {
                let statement = statement.clone();
                Box::pin(async move {
                    let described = |error: tokio_postgres::Error| crate::postgres::described(&error);
                    let mut postgres = crate::project::Job { app: given.app, name: given.name, value: Arc::new(()), ends: given.ends }.postgres().await?;
                    // one statement may take the whole run, not a request's time
                    let transaction = postgres.transaction().await.map_err(described)?;
                    transaction.batch_execute(&format!("SET LOCAL statement_timeout = '{}s'", constant::JOB_RUN_SEC_MAX)).await.map_err(described)?;
                    let changed = transaction.execute(statement.as_ref(), &[]).await.map_err(described)?;
                    transaction.commit().await.map_err(described)?;
                    Ok(format!("rows changed: {changed}"))
                }) as std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>
            }) as crate::project::JobHandler);
            continue;
        }
        match crate::job::ELECTRON.iter().find(|(name, _)| *name == scheduled.name) {
            Some((_, run)) => {
                let run = *run;
                handler.push(Arc::new(move |given: crate::project::Run| run(crate::project::Job { app: given.app, name: given.name, value: Arc::new(()), ends: given.ends })) as crate::project::JobHandler);
            }
            // `load` lists a project job only where the program declared it: one handler per job, in order
            None => handler.push(own_handler.remove(&scheduled.name).expect("a project job is declared by the program (load checked it)")),
        }
    }
    let job = handler;
    // before anything reads one (static files below are first)
    constant::tune(loaded.tuned);
    response::rule_message_set(loaded.postgres_schema.message.clone());
    // Electron's three packed pages and the project's `static` (in Electron's repo, the packed pages themselves: `load::Folder`)
    let electron = vec![(openapi::PAGE_NAME, response::Kept::new(openapi::PAGE, constant::HTML_KIND)), (monitor::PAGE_NAME, response::Kept::new(monitor::PAGE, constant::HTML_KIND))];
    let static_folder = match loaded.folder {
        load::Folder::Project => Some(std::path::Path::new(constant::STATIC_FOLDER)),
        load::Folder::Electron => None,
    };
    let pages = page::read(static_folder, electron)?;
    let config = &loaded.config;
    if let Some(root_page) = config.root_page.as_ref().filter(|page| !pages.name.contains(page)) {
        return Err(vec![format!("'server.root_page' must be null or a page ({}); got '{root_page}'", pages.name.join(", "))]);
    }
    match loaded.source {
        load::Source::File => say(&format!("secrets read from {}, settings from {}", constant::ENV_FILE, constant::SETTINGS_FILE)),
        load::Source::Environment => say(&format!("secrets read from the environment (no {} file), settings from {}", constant::ENV_FILE, constant::SETTINGS_FILE)),
    }
    if let load::Folder::Electron = loaded.folder {
        say("the root of Electron's repo, its files as packed: run as the empty project");
    }
    // named, never shown
    if !setting.is_empty() || !secret.is_empty() {
        let names = |list: Vec<&String>| if list.is_empty() { "none".to_string() } else { list.iter().map(|name| name.as_str()).collect::<Vec<_>>().join(", ") };
        say(&format!("the program's settings read: {}; secrets: {}", names(setting.iter().map(|(name, _)| name).collect()), names(secret.iter().collect())));
    }
    say(&format!("server.is_read_only={}", config.is_read_only));
    say(&format!("{} read (tables: {})", constant::SCHEMA_FILE, loaded.postgres_schema.table.len()));
    say(&format!("{} read (routes: {}; with access: {})", constant::API_FILE, loaded.api.len(), loaded.access.len()));
    let count = |key: &str| loaded.sent.get(key).and_then(serde_json::Value::as_object).map_or(0, serde_json::Map::len);
    say(&format!("sent to anyone by GET /info: {} (label tables: {}; public keys: {})", load::SENT.join(", "), count(load::LABEL), count(load::PUBLIC)));
    say(&format!("user.signup_role={:?}", config.signup_role));
    say(&format!("server.is_behind_proxy={}", config.is_behind_proxy));
    say(&format!("server.cors_origin={:?}", config.cors_origin));
    loaded.tuned_changed.iter().for_each(|changed| say(changed));
    say(&format!("schedule ({}): {}", config.timezone, loaded.job.iter().map(|job| format!("{} {}", job.name, job.schedule_text)).collect::<Vec<_>>().join(", ")));
    Ok(Read { loaded, registered, job, job_statement, functions, pages })
}

// 2. the pool, and `GET /health`'s own pool
pub async fn connect(config: &crate::config::Config) -> Result<(deadpool_postgres::Pool, deadpool_postgres::Pool), Vec<String>> {
    let pool = postgres::pool_create(&config.config_postgres_url, config.is_read_only, constant::tuned().postgres_pool_size_max, true).map_err(|error| vec![format!("'config_postgres_url' is {error}")])?;
    postgres::ping(&pool).await.map_err(|error| vec![error])?;
    // Postgres reads every local time (`function/job.rs`): a zone it names. Never a POSIX offset (`UTC+5`), which Postgres reads with the sign inverted
    let is_zone: bool = pool.get().await.map_err(|error| vec![format!("postgres cannot be reached: {error}")])?.query_one("SELECT EXISTS (SELECT 1 FROM pg_timezone_names WHERE name = $1)", &[&config.timezone]).await.map_err(|error| vec![format!("'{}' cannot be checked: {}", load::path(load::SERVER, "timezone"), crate::postgres::described(&error))])?.get(0);
    if !is_zone {
        return Err(vec![format!("'{}' must be a time zone Postgres names (UTC, Asia/Kolkata, Europe/Berlin; SELECT name FROM pg_timezone_names), never an offset such as UTC+5, got '{}'", load::path(load::SERVER, "timezone"), config.timezone)]);
    }
    let health = postgres::pool_create(&config.config_postgres_url, config.is_read_only, constant::POSTGRES_HEALTH_POOL_SIZE, true).map_err(|error| vec![format!("'config_postgres_url' is {error}")])?;
    say("postgres connected");
    Ok((pool, health))
}

// applies nothing
async fn plan(pool: &deadpool_postgres::Pool, postgres_schema: &crate::postgres::schema::Schema) {
    let (changed, statements) = match apply::preview(pool, postgres_schema).await {
        Ok(plan) => plan,
        Err(errors) => stop(&errors),
    };
    // the file's own SQL is no change: it runs at every start, after everything above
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

pub struct Ready {
    pub app: App,
    router: axum::Router,
}

// 3-5 plus shared state and timers.
pub async fn prepare(read: Read, pool: deadpool_postgres::Pool, health: deadpool_postgres::Pool) -> Result<Ready, Vec<String>> {
    let Read { loaded, registered, job, job_statement, functions, pages } = read;
    let load::Loaded { config, setting, secret, postgres_schema, sent, api, access, route, job: schedules, .. } = loaded;
    let (signup_role, timezone) = (config.signup_role.clone(), config.timezone.clone());
    let page::Pages { page, file, name: page_name } = pages;
    // checked when the settings were read
    let cors = middleware::Cors::read(&config.cors_origin).unwrap_or(middleware::Cors::None);
    // 3. schema: applied, or read-only: only checked
    if config.is_read_only {
        apply::verify(&pool, &postgres_schema).await?;
        say("postgres schema checked, nothing applied (server.is_read_only is true)");
    } else {
        match apply::apply(&pool, &postgres_schema).await? {
            changed if changed.is_empty() => say("postgres schema applied, nothing to change"),
            changed => say(&format!("postgres schema applied, changed: {}", changed.join(", "))),
        }
        // 4. root user
        let done = users::root_set(&pool, &config.config_root_user_password, &middleware::permission_ids(&api)).await.map_err(|error| vec![error])?;
        say(&format!("root user {done}"));
        let held = users::permissions_kept(&pool, &middleware::permission_ids(&api)).await.map_err(|error| vec![error])?;
        if held > 0 {
            say(&format!("permissions no route has removed from users: {held}"));
        }
        let closed = function::job::stuck_close(&pool).await.map_err(|error| vec![error])?;
        if closed > 0 {
            say(&format!("job runs left running by a stopped server closed as errors: {closed}"));
        }
    }

    // 5. routes; a wrong statement stops here
    let write = object::writables(&access, &postgres_schema);
    let checked: Vec<&str> = route.iter().filter(|written| written.entry.check_sql.is_some()).map(|written| written.route.key.as_str()).collect();
    let row = object::row_columns(&write, &checked)?;
    let route = function::route::prepare(&pool, route, functions.into_iter().map(|(name, handler)| (name.to_string(), handler)).collect(), registered.into_iter().collect(), &row).await;
    // each job in SQL prepared once, after the schema (its tables exist), so a statement Postgres refuses stops the start; all
    // sent together, and listed with the routes' problems
    let client = pool.get().await.map_err(|error| vec![format!("postgres cannot be reached: {error}")])?;
    let prepared = futures_util::future::join_all(job_statement.iter().map(|JobStatement { statement, .. }| client.prepare(statement))).await;
    drop(client);
    let refused: Vec<String> = job_statement.iter().zip(prepared).filter_map(|(JobStatement { job, file, .. }, prepared)| prepared.err().map(|error| format!("job '{job}': '{file}': {}", crate::postgres::described(&error)))).collect();
    let route = match route {
        Ok(route) if refused.is_empty() => route,
        Ok(_) => return Err(refused),
        Err(errors) => return Err(errors.into_iter().chain(refused).collect()),
    };
    let own = route.iter().filter(|ready| !ready.route.is_core).count();
    if own > 0 {
        say(&format!("the project's own routes are ready: {own}"));
    }
    // Redis: connected only when a route keeps its cache or rate limit there (`load` refused one without `config_redis_url`)
    let redis_route = api.values().filter(|entry| entry.cache.is_some_and(|cache| cache.mode.is_some()) || entry.rate_limit.is_some_and(|rate_limit| rate_limit.mode.is_some())).count();
    let redis = match (config.config_redis_url.as_deref(), redis_route) {
        (None, _) => None,
        (Some(_), 0) => {
            say("config_redis_url is set and no route keeps its cache or rate limit in Redis: not connected");
            None
        }
        (Some(url), _) => {
            let database: String = pool.get().await.map_err(|error| vec![format!("postgres cannot be reached: {error}")])?.query_one("SELECT current_database()", &[]).await.map_err(|error| vec![crate::postgres::described(&error)])?.get(0);
            let redis = crate::redis::connect(url, crate::redis::prefix(&config.config_postgres_url, &database)).await.map_err(|error| vec![error])?;
            say(&format!("redis connected (routes keeping their cache or rate limit there: {redis_route})"));
            Some(redis)
        }
    };
    let jobs: Vec<function::job::Registered> = schedules.into_iter().zip(job).map(|(load::Scheduled { name, schedule_text, schedule, value, .. }, handler)| function::job::Registered { name, schedule_text, schedule, value, handler }).collect();

    // 6. serve
    users::prepare();
    let read: std::collections::HashMap<&'static str, read::Tables> = access::routes(&access).into_iter().filter(|route| route.is_engine_read()).map(|route| (route.key, access::read_tables(&access, &postgres_schema, route.key))).collect();
    // Electron's keys, then settings.json's `limit` (Electron's fixed limits added), `label`, `public`
    let mut said = serde_json::Map::new();
    said.insert("version".to_string(), env!("CARGO_PKG_VERSION").into());
    said.insert("signup_role".to_string(), serde_json::json!(signup_role));
    // served so a page never sends what Electron refuses
    let mut sent = sent;
    if let Some(serde_json::Value::Object(limit)) = sent.get_mut(load::LIMIT) {
        let tuned = constant::tuned();
        for (key, value) in [
            ("password_length_min", serde_json::json!(constant::PASSWORD_LENGTH_MIN)),
            ("password_length_max", serde_json::json!(constant::PASSWORD_LENGTH_MAX)),
            ("request_body_bytes_max", serde_json::json!(constant::REQUEST_BODY_BYTES_MAX)),
            ("import_row_max", serde_json::json!(constant::IMPORT_ROW_MAX)),
            ("import_body_bytes_max", serde_json::json!(constant::IMPORT_BODY_BYTES_MAX)),
            ("route_file_bytes_max", serde_json::json!(tuned.route_file_mb_max * constant::MB_BYTES)),
        ] {
            limit.insert(key.to_string(), value);
        }
    }
    said.insert("permission".to_string(), middleware::permission_names(&api));
    let label = sent.get(load::LABEL).and_then(serde_json::Value::as_object).cloned().unwrap_or_default();
    said.extend(sent);
    let info = response::Kept::new(serde_json::json!({"status": constant::RESPONSE_STATUS_OK, "message": said}).to_string(), constant::JSON_KIND);
    let users = access::Users::new(&access, &postgres_schema);
    // user updates and signup: listed with the columns their access allows
    let open: [(&str, &[router::input::Taken]); 3] = [(access::MY_PROFILE_UPDATE, &users.my_update), (access::ADMIN_USER_UPDATE, &users.admin_update), (access::SIGNUP, &users.signup)];
    // PgWeb listed where it is served (`router::create`)
    let listed: Vec<String> = page_name.iter().cloned().chain((config.is_pgweb && !config.is_behind_proxy).then(|| crate::pgweb::PAGE_NAME.to_string())).collect();
    let openapi = response::Kept::new(openapi::document(&route.iter().map(|ready| &*ready.route).collect::<Vec<_>>(), &api, &openapi::tables(&read, &write), &listed, &open), constant::JSON_KIND);
    let app: App = Arc::new(AppState { config, setting, secret, job: function::job::Registry::new(timezone, jobs), buffer: buffer::Buffer::new(), shared: postgres::Shared::new(pool.clone()), pool, health: function::health::Health::new(health), api, signup_role, openapi, info, label, page, file, rate_limit_counters: middleware::RateLimitCounters::new(), ended: function::token::Ended::new(), log: log::Buffer::new(), read, users, write, cache: cache::Store::new(constant::CACHE_BYTES_MAX, constant::CACHE_ANSWER_BYTES_MAX, constant::CACHE_SHARD_COUNT), redis, cors, started: std::time::Instant::now(), memory: monitor::MemoryHistory::default() });
    monitor::memory_sample_start(app.clone());
    middleware::ended_cleanup_start(app.clone());
    // only on a writable database
    if !app.config.is_read_only && app.api.values().any(|entry| !entry.is_unlogged) {
        log::flush_start(app.clone());
    }
    app.shared.warm().await;
    if !app.config.is_read_only {
        buffer::flush_start(app.clone());
    }
    let router = router::create(app.clone(), route);
    Ok(Ready { app, router })
}

// jobs too when `is_job` (and writable). On stop: no new job runs, requests finish, a running job keeps the remaining time, buffered rows and log lines are written
pub async fn serve_until(ready: Ready, listener: tokio::net::TcpListener, until: impl std::future::Future<Output = ()>, is_job: bool) {
    let Ready { app, router } = ready;
    let jobs = function::job::start(&app, is_job && !app.config.is_read_only);
    // while serving only: a stopped server (`electron test` then drops its database) checks nothing
    let health = function::health::start(app.clone());
    let asked = serve(listener, router, until, || jobs.stop(&app)).await;
    health.abort();
    jobs.finish(&app, asked + std::time::Duration::from_secs(constant::SHUTDOWN_WAIT_SEC)).await;
    if !app.config.is_read_only {
        buffer::flush_last(&app.pool, &app.buffer, &app.log).await;
        log::flush(&app.pool, &app.log).await;
    }
    say("stopped");
}

// `--json`: each unformatted file under `--check` is its own problem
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
        (false, false) if differ.is_empty() => say("the files are in layout"),
        (false, false) => say(&format!("laid out: {}", differ.join(", "))),
    }
}

// names files written (never `.env` contents) and next commands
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

// one task per connection. No request within CONNECTION_IDLE_SEC: closed (silent or slow callers can't hold connections; idle ones don't delay stop). On stop: no new connections, requests finish, the rest closed after SHUTDOWN_WAIT_SEC.
// `asked` called once when `until` ends; answers when that was
pub(crate) async fn serve(listener: tokio::net::TcpListener, router: axum::Router, until: impl std::future::Future<Output = ()>, asked: impl FnOnce()) -> tokio::time::Instant {
    use hyper_util::rt::{TokioIo, TokioTimer};
    use tower_service::Service;
    // HTTP/1.1: what browsers, tools and proxies speak to a server without its own TLS
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder.timer(TokioTimer::new()).header_read_timeout(std::time::Duration::from_secs(constant::CONNECTION_IDLE_SEC));
    let graceful = hyper_util::server::graceful::GracefulShutdown::new();
    let mut stopping = std::pin::pin!(until);
    loop {
        let (stream, address) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                // accept failed (system limit): others go on, retried
                Err(error) => {
                    eprintln!("electron: a connection could not be taken: {error}");
                    tokio::time::sleep(std::time::Duration::from_millis(constant::ACCEPT_RETRY_MS)).await;
                    continue;
                }
            },
            () = &mut stopping => break,
        };
        let _ = stream.set_nodelay(true);
        let router = router.clone();
        let service = hyper::service::service_fn(move |mut request: hyper::Request<hyper::body::Incoming>| {
            // `ConnectInfo`, for the routes and middleware that ask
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

pub(crate) async fn stop_asked() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("the terminate signal can be listened for");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}

// host sets PORT (Azure); else the built-in port
fn port_read() -> u16 {
    match std::env::var(constant::PORT_ENV) {
        Err(_) => constant::PORT,
        Ok(value) => match value.parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => stop(&[format!("{} must be a number from 1 to 65535, got '{value}'", constant::PORT_ENV)]),
        },
    }
}
