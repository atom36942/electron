use super::*;

const ENV: &str = "# electron\nconfig_postgres_url=postgres://localhost/electron_agent?sslmode=disable\n\nconfig_token_secret_key=0123456789abcdef0123456789abcdef\nconfig_root_user_password=password-1\n";

// only `user.signup_role` [2, 3] written (every other key at its default); `changes`: (path, value) at any depth, null removes it
fn with(changes: &[(&str, Value)]) -> String {
    let mut file = json!({USER: {SIGNUP_ROLE: [2, 3]}});
    for (at, value) in changes {
        let mut keys: Vec<&str> = at.split('.').collect();
        let last = keys.pop().unwrap();
        let mut place = &mut file;
        for key in keys {
            place = place.as_object_mut().unwrap().entry(key.to_string()).or_insert_with(|| json!({}));
        }
        let place = place.as_object_mut().unwrap();
        if value.is_null() { place.remove(last); } else { place.insert(last.to_string(), value.clone()); }
    }
    // a group a removal empties is left out, as a project leaves it
    file.as_object_mut().unwrap().retain(|_, group| !group.as_object().is_some_and(Map::is_empty));
    file.to_string()
}

fn checked(env: &str, changes: &[(&str, Value)], own: &Own) -> Result<Checked, Vec<String>> {
    check(file_pairs(env)?, &with(changes), own)
}

fn errors(env: &str, changes: &[(&str, Value)]) -> Vec<String> {
    checked(env, changes, &Own::default()).err().expect("the settings are refused")
}

fn jobs(checked: &Checked) -> Vec<(&str, &str, Schedule)> {
    checked.job.iter().map(|job| (job.name.as_str(), job.schedule_text.as_str(), job.schedule.clone())).collect()
}

// every secret, and every own key, is a config.rs field of the same name
#[test]
fn every_key_is_declared_in_config() {
    let declared = include_str!("../../config.rs");
    for key in KEYS.iter().chain(OWN.iter()) {
        assert!(declared.contains(&format!("    pub {key}: ")), "config.rs has no field {key}");
    }
}

// the settings topic has a row for each group and each Electron key
#[test]
fn every_key_is_in_the_guides_table() {
    let guide = include_str!("../../../docs/guide/settings.md");
    for group in GROUP {
        assert!(guide.contains(&format!("| `{group}` |")), "no row for `{group}` in docs/guide/settings.md");
    }
    for (group, keys) in SETTING_GROUP {
        for key in keys {
            assert!(guide.contains(&format!("| `{}` |", path(group, key))), "no row for `{}` in docs/guide/settings.md", path(group, key));
        }
    }
}

// a setting group's keys are the own keys and its tunables, nothing else; every tunable sits in a setting group or an Electron job
#[test]
fn every_tunable_has_its_place() {
    let mut keys: Vec<&str> = SETTING_GROUP.iter().flat_map(|(_, keys)| keys.iter().copied()).collect();
    let mut expected: Vec<&str> = OWN.iter().copied().chain(TUNABLE.iter().filter(|tunable| !tunable.group.starts_with(JOB)).map(|tunable| tunable.name)).collect();
    expected.sort();
    keys.sort();
    assert_eq!(keys, expected);
    let electron: Vec<String> = crate::job::names().into_iter().map(job_path).collect();
    for tunable in TUNABLE {
        assert!(electron_keys(tunable.group).contains(&tunable.name) || electron.contains(&tunable.group.to_string()), "{}.{}", tunable.group, tunable.name);
    }
}

// Electron's repo settings.json is the defaults: every group, key and job of Electron's, each tunable at its default
#[test]
fn the_packed_settings_are_every_default() {
    let file = settings_default();
    assert_eq!(file.keys().map(String::as_str).collect::<Vec<_>>(), GROUP);
    for (group, keys) in SETTING_GROUP {
        assert_eq!(file[group].as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(), keys, "{group}");
    }
    assert_eq!((&file[LABEL], &file[PUBLIC]), (&json!({}), &json!({})));
    for name in crate::job::names() {
        assert_eq!(file[JOB][name].as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(), job_keys(name), "{name}");
    }
    for tunable in TUNABLE {
        let group = tunable.group.split('.').fold(&Value::Object(file.clone()), |value, key| &value[key]).clone();
        assert_eq!(group[tunable.name], json!(tunable.default), "{}.{}", tunable.group, tunable.name);
        assert!(self::tunable(tunable.group, tunable.name).is_some());
    }
}

#[test]
fn every_key_is_read() {
    let checked = checked(ENV, &[], &Own::default()).expect("the settings are accepted");
    assert_eq!(jobs(&checked), [("log_api_cleanup", "daily 02:00", Schedule::Daily(2, 0)), ("job_run_cleanup", "daily 02:00", Schedule::Daily(2, 0))]);
    let config = checked.config;
    assert_eq!((config.config_postgres_url.as_str(), config.config_token_secret_key.as_str(), config.config_root_user_password.as_str()), ("postgres://localhost/electron_agent?sslmode=disable", "0123456789abcdef0123456789abcdef", "password-1"));
    assert!(!config.is_read_only && !config.is_behind_proxy && config.cors_origin.is_empty() && config.root_page.as_deref() == Some("api"));
    assert_eq!((config.signup_role.as_slice(), config.timezone.as_str()), (&[2, 3][..], "UTC"));
    assert_eq!(checked.limit["read_limit_max"], 1000);
    assert_eq!(checked_root(json!("monitor")).as_deref(), Some("monitor"));
    // left out: the API page; written null: `/` only says it is up
    assert_eq!(checked_root(Value::Null).as_deref(), Some("api"));
    let null = check(file_pairs(ENV).unwrap(), &json!({"server": {"root_page": null}}).to_string(), &Own::default()).expect("null is accepted");
    assert_eq!(null.config.root_page, None);
}

fn checked_root(page: Value) -> Option<String> {
    checked(ENV, &[("server.root_page", page)], &Own::default()).expect("the settings are accepted").config.root_page
}

#[test]
fn cors_origins_are_none_any_or_a_list_of_origins() {
    use crate::router::middleware::Cors;
    let list = |items: &[&str]| items.iter().map(|item| item.to_string()).collect::<Vec<_>>();
    assert_eq!(Cors::read(&[]), Ok(Cors::None));
    assert_eq!(Cors::read(&list(&["*"])), Ok(Cors::Any));
    assert_eq!(Cors::read(&list(&["https://app.example.com", "http://localhost:5173"])), Ok(Cors::Only(list(&["https://app.example.com", "http://localhost:5173"]))));
    for wrong in [&["app.example.com"][..], &["https://app.example.com/"], &["https://app.example.com/page"], &["https://a.example.com", "https://a.example.com"], &["https://a.example.com", "*"], &["https://"], &["ftp://a.example.com"], &["https://a b.example.com"], &[""]] {
        assert!(Cors::read(&list(wrong)).is_err(), "{wrong:?}");
    }
    assert_eq!(errors(ENV, &[("server.cors_origin", json!(["app.example.com"]))]), ["'server.cors_origin' must be [] (none), [\"*\"] (any), or origins, each http:// or https:// with its host and no path, each once ([\"https://app.example.com\"]); got [\"app.example.com\"]"]);
    assert_eq!(errors(ENV, &[("server.cors_origin", json!("none"))]), ["'server.cors_origin' must be a list of texts: [] for none, [\"*\"] for any, or origins; got \"none\""]);
}

#[test]
fn signup_roles_are_a_list_never_the_root_role() {
    let roles = |value: Value| checked(ENV, &[("user.signup_role", value)], &Own::default()).map(|checked| checked.config.signup_role);
    assert_eq!((roles(json!([2, 3])), roles(json!([5])), roles(Value::Null)), (Ok(vec![2, 3]), Ok(vec![5]), Ok(vec![])));
    for wrong in [json!([1]), json!([2, 1]), json!([2, 2]), json!(["2"]), json!("2"), json!({})] {
        assert!(roles(wrong.clone()).unwrap_err()[0].starts_with("'user.signup_role' must be a list of roles of 2 or more, each once"), "{wrong}");
    }
}

#[test]
fn a_setting_of_the_wrong_kind_stops() {
    assert_eq!(errors(ENV, &[("server.is_read_only", json!("yes")), ("server.root_page", json!("")), ("server.timezone", json!(5)), ("server.is_behind_proxy", json!(1)), ("public", json!([]))]), [
        "'public' must be an object of values pages read ({} for none), got []",
        "'server.is_behind_proxy' must be true or false, got 1",
        "'server.is_read_only' must be true or false, got \"yes\"",
        "'server.root_page' must be null (no page) or a page's name, got \"\"",
        "'server.timezone' must be a time zone's name (UTC, Asia/Kolkata), got 5",
    ]);
}

// .env: every key; settings.json: Electron's keys left out at their default, nothing unknown, nothing written that says nothing
#[test]
fn a_missing_unknown_or_default_key_stops() {
    assert_eq!(check(Vec::new(), "{}", &Own::default()).err().unwrap(), [".env: missing key 'config_postgres_url'", ".env: missing key 'config_token_secret_key'", ".env: missing key 'config_root_user_password'"]);
    let settings = |text: &str| check(file_pairs(ENV).unwrap(), text, &Own::default()).err().unwrap_or_default();
    assert!(settings("{}").is_empty());
    let said = |at: &str, is: &str| format!("settings.json: '{at}' says nothing ({is}): leave it out, a missing key holds Electron's default ('electron format' does it)");
    assert_eq!(settings(&json!({"server": {}, "user": {}, "limit": {}, "label": {}, "job": {}, "public": {}}).to_string()), [said("label", "{}"), said("public", "{}"), said("server", "{}"), said("user", "{}"), said("limit", "{}"), said("job", "{}")]);
    assert_eq!(settings(&json!({"server": {"timezone": "UTC", "root_page": "api"}, "job": {"job_run_cleanup": {"schedule": "daily 02:00"}, "log_api_cleanup": {}}}).to_string()), [
        said("server.timezone", "Electron's default, \"UTC\""), said("server.root_page", "Electron's default, \"api\""),
        said("job.log_api_cleanup", "{}"), said("job.job_run_cleanup.schedule", "Electron's default, \"daily 02:00\""),
    ]);
    let found = errors(&format!("{ENV}config_cors_origin=none\nconstant_read_limit_max=5\n"), &[("limit.read_limit_mx", json!(5)), ("job.nightly", json!({"schedule": "off"})), ("partner", json!({"url": "https://p"})), ("job.log_api_cleanup.days", json!(30))]);
    assert_eq!(found.len(), 6, "{found:?}");
    assert!(found[0].starts_with(".env: unknown key 'config_cors_origin': it holds only the secrets config_postgres_url, config_token_secret_key, config_root_user_password (each required), config_redis_url (optional"));
    assert!(found[1].starts_with(".env: unknown key 'constant_read_limit_max'"));
    assert_eq!(found[2..], [
        "settings.json: unknown key 'partner': the groups are Electron's (server, user, limit, label, job, public) and those the program declares (none)",
        "settings.json: unknown key 'limit.read_limit_mx': limit holds Electron's read_limit_default, read_limit_max, read_answer_mb, export_row_max, static_mb_max, route_file_mb_max and the keys the program declares (.setting::<Type>(\"limit.<key>\")): none",
        "settings.json: unknown key 'job.nightly': job holds Electron's jobs (log_api_cleanup, job_run_cleanup), jobs in SQL (\"sql\": a file of 'sql') and those the program registers (.job(\"<name>\", run)): none",
        "settings.json: unknown key 'job.log_api_cleanup.days': Electron's job holds schedule, retention_day",
    ]);
    assert_eq!(errors(ENV, &[("user", json!(5))]), ["settings.json: 'user' must be an object: user holds Electron's signup_role, access_token_expire_sec, refresh_token_expire_sec and the keys the program declares (.setting::<Type>(\"user.<key>\")): none"]);
}

#[test]
fn a_limit_written_is_taken_and_one_out_of_range_stops() {
    let read = checked(ENV, &[("job.log_api_cleanup.retention_day", json!(90)), ("limit.static_mb_max", json!(512))], &Own::default()).expect("the settings are accepted");
    assert_eq!((read.tuned.log_api_retention_day, read.tuned.static_mb_max, read.tuned.read_limit_max), (90, 512, 1000));
    assert_eq!(read.tuned_changed, ["limit.static_mb_max=512 (MB; default 64)", "job.log_api_cleanup.retention_day=90 (days; default 30)"]);
    assert_eq!(errors(ENV, &[("job.log_api_cleanup.retention_day", json!(0)), ("limit.export_row_max", json!("many")), ("server.object_buffer_flush_sec", json!(1.5)), ("server.postgres_pool_size_max", json!(16))]), [
        "'server.postgres_pool_size_max' must be a whole number from 32 to 512 (connections), got 16",
        "'server.object_buffer_flush_sec' must be a whole number from 1 to 60 (seconds), got 1.5",
        "'limit.export_row_max' must be a whole number from 1 to 10000000 (rows), got \"many\"",
        "'job.log_api_cleanup.retention_day' must be a whole number from 1 to 3650 (days), got 0",
    ]);
    assert_eq!(errors(ENV, &[("limit.read_limit_default", json!(500)), ("limit.read_limit_max", json!(200))]), ["'limit.read_limit_default' (500) must not be more than 'limit.read_limit_max' (200)"]);
}

#[derive(serde::Deserialize, serde::Serialize, Debug, PartialEq)]
struct Sync {
    url: String,
    timeout_sec: u32,
}

// exactly what the program declares, in its groups, each value read into its type exactly; a secret in .env
#[test]
fn the_programs_own_is_declared_typed_and_written_once() {
    let setting = [("limit.upload_row_max".to_string(), crate::project::reader::<u32>()), ("partner".to_string(), crate::project::reader::<Sync>()), ("sla.day_max".to_string(), crate::project::reader::<u32>()), ("sla.holiday".to_string(), crate::project::reader::<Vec<String>>())];
    let job = [("partner_sync".to_string(), crate::project::reader::<Sync>()), ("report".to_string(), crate::project::reader::<()>())];
    let secret = ["partner_key".to_string()];
    let own = Own { setting: &setting, secret: &secret, job: &job };
    let good = [("limit.upload_row_max", json!(5000)), ("partner", json!({"url": "https://p", "timeout_sec": 5})), ("sla", json!({"day_max": 5, "holiday": ["2027-01-26"]})), ("job.partner_sync", json!({"schedule": "every 15m", "url": "https://x", "timeout_sec": 30})), ("job.report", json!({"schedule": "off"}))];
    let read = checked(&format!("{ENV}app_partner_key=a=b\n"), &good, &own).expect("the settings are accepted");
    assert_eq!((*read.setting["limit.upload_row_max"].downcast_ref::<u32>().unwrap(), *read.setting["sla.day_max"].downcast_ref::<u32>().unwrap(), read.secret["partner_key"].as_str()), (5000, 5, "a=b"));
    assert_eq!(read.setting["partner"].downcast_ref::<Sync>(), Some(&Sync { url: "https://p".to_string(), timeout_sec: 5 }));
    assert_eq!(read.limit["upload_row_max"], 5000);
    assert_eq!(read.job[2].value.downcast_ref::<Sync>(), Some(&Sync { url: "https://x".to_string(), timeout_sec: 30 }));
    assert_eq!(jobs(&read)[2..], [("partner_sync", "every 15m", Schedule::EveryMinute(15)), ("report", "off", Schedule::Off)]);
    // missing: secret, settings, groups, jobs; then wrong values, each named
    assert_eq!(checked(ENV, &[], &own).err().unwrap(), [
        ".env: missing key 'app_partner_key': the program declares the secret 'partner_key'",
        "settings.json: missing key 'partner'",
        "settings.json: missing key 'limit.upload_row_max'", "settings.json: missing key 'sla.day_max'", "settings.json: missing key 'sla.holiday'",
        "settings.json: missing key 'job.partner_sync'", "settings.json: missing key 'job.report'",
    ]);
    let wrong = [("limit.upload_row_max", json!("5000")), ("partner", json!({"url": "https://p"})), ("sla", json!({"day_max": 5, "holiday": [], "extra": 1})), ("job.partner_sync", json!({"schedule": "off", "url": "https://x", "timeout": 30})), ("job.report", json!({"schedule": "off", "extra": 1}))];
    let found = checked(&format!("{ENV}app_partner_key=a\napp_partner_key=b\napp_other=c\n"), &wrong, &own).err().unwrap();
    assert_eq!(found, [
        ".env: key 'app_partner_key' is set twice",
        ".env: unknown key 'app_other': a secret of the project's own is accepted only when its program declares it (.secret(\"other\")), and it declares app_partner_key",
        "settings.json: unknown key 'sla.extra': it holds exactly the keys the program declares (.setting::<Type>(\"sla.<key>\")): day_max, holiday",
        "'limit.upload_row_max': invalid type: string \"5000\", expected u32",
        "'partner': missing field `timeout_sec`",
        "'job.partner_sync': missing field `timeout_sec`",
        "'job.report': invalid type: map, expected unit",
    ], "{found:#?}");
    let found = checked(&format!("{ENV}app_partner_key=a\n"), &[good[0].clone(), good[1].clone(), good[2].clone(), ("job.partner_sync", json!({"schedule": "hourly", "url": "https://x", "timeout_sec": 30, "retry": 2})), ("job.report", json!({}))], &own).err().unwrap();
    assert_eq!(found, [
        "unknown key 'job.partner_sync.retry': the program's type has no such field",
        format!("'job.partner_sync.schedule': 'hourly' is no schedule: {}", crate::function::job::SCHEDULE_FORMS).as_str(),
        "settings.json: missing key 'job.report.schedule'",
    ]);
}

// `config_redis_url`: optional, set once, a redis:// or rediss:// URL; set and used by no route, accepted
#[test]
fn the_redis_url_is_optional_and_a_redis_url() {
    let url = |env: &str| checked(env, &[], &Own::default()).map(|checked| checked.config.config_redis_url);
    assert_eq!(url(ENV), Ok(None));
    assert_eq!(url(&format!("{ENV}config_redis_url=rediss://:secret@cache.example.net:6380\n")), Ok(Some("rediss://:secret@cache.example.net:6380".to_string())));
    assert_eq!(errors(&format!("{ENV}config_redis_url=http://localhost:6379\n"), &[]), ["'config_redis_url' must start with redis:// or rediss://"]);
    assert_eq!(errors(&format!("{ENV}config_redis_url=redis://a\nconfig_redis_url=redis://b\n"), &[]), [".env: key 'config_redis_url' is set twice"]);
    // the guide's .env table: every key
    let guide = include_str!("../../../docs/guide/settings.md");
    for key in KEYS.iter().chain([&KEY_REDIS_URL]) {
        assert!(guide.contains(&format!("| `{key}` |")), "no row for `{key}` in docs/guide/settings.md");
    }
}

// "mode": "redis" in cache or rate_limit, on any route; "memory" says nothing, another word is unknown; without
// config_redis_url each such route is named
#[test]
fn a_route_keeps_its_cache_or_rate_limit_in_redis_only_with_a_redis_url() {
    let electron = crate::router::electron_names();
    let text = r#"{"GET /health": {"rate_limit": {"limit": 5, "window_sec": 60, "mode": "redis"}}, "GET /info": {"cache": {"ttl_sec": 5, "is_per_user": false, "mode": "redis"}}, "GET /day": {"id": 1000, "is_public": true, "rate_limit": {"limit": 5, "window_sec": 60, "mode": "redis"}, "cache": {"ttl_sec": 5, "is_per_user": false, "mode": "redis"}, "sql": "a"}}"#;
    let (api, _, _) = api_read(text, &electron, &[]).unwrap();
    assert!(api["GET /info"].cache.is_some_and(|cache| cache.mode == Some(Mode::Redis)) && api["GET /day"].rate_limit.is_some_and(|rate_limit| rate_limit.mode == Some(Mode::Redis)));
    assert!(api["GET /openapi.json"].rate_limit.is_none_or(|rate_limit| rate_limit.mode.is_none()));
    let config = |url: Option<&str>| {
        let mut config = checked(ENV, &[], &Own::default()).unwrap().config;
        config.config_redis_url = url.map(str::to_string);
        config
    };
    assert_eq!(redis_needed(&api, &config(None)), [
        "'GET /day': cache and rate_limit \"mode\": \"redis\" needs 'config_redis_url' in .env (see 'electron guide cache')",
        "'GET /health': rate_limit \"mode\": \"redis\" needs 'config_redis_url' in .env (see 'electron guide rate-limit')",
        "'GET /info': cache \"mode\": \"redis\" needs 'config_redis_url' in .env (see 'electron guide cache')",
    ]);
    assert!(redis_needed(&api, &config(Some("redis://localhost:6379"))).is_empty());
    let refused = |text: &str| api_read(text, &electron, &[]).err().expect("the file is refused").join("; ");
    assert_eq!(refused(r#"{"GET /info": {"rate_limit": {"limit": 5, "window_sec": 60, "mode": "memory"}}}"#), "'GET /info': rate_limit \"mode\": \"memory\" says nothing (kept in this server's memory unless written \"redis\"): leave it out ('electron format' does it)");
    assert!(refused(r#"{"GET /info": {"cache": {"ttl_sec": 5, "is_per_user": false, "mode": "disk"}}}"#).contains("'GET /info': unknown variant `disk`, expected `redis`"));
}

#[test]
fn env_lines_are_strict() {
    assert_eq!(errors(&format!("{ENV}hello\n"), &[]), [".env line 6: expected key=value"]);
    assert_eq!(errors(&ENV.replace("=password-1", "=\"password-1\""), &[]), [".env line 5: write the value of 'config_root_user_password' without quotes"]);
    assert_eq!(errors(&format!("{ENV}config_root_user_password=other-1\n"), &[]), [".env: key 'config_root_user_password' is set twice"]);
    let text = ENV.replace("postgres://localhost/electron_agent?sslmode=disable", "mysql://localhost/x").replace("0123456789abcdef0123456789abcdef", "short").replace("password-1", "abc");
    assert_eq!(errors(&text, &[]), [
        "'config_postgres_url' must start with postgres:// or postgresql://",
        "'config_token_secret_key' must be at least 32 characters, got 5",
        "'config_root_user_password' must be 8 to 200 characters, got 3",
    ]);
    assert_eq!(errors(&ENV.replace("password-1", &"p".repeat(201)), &[]), ["'config_root_user_password' must be 8 to 200 characters, got 201"]);
    assert_eq!(check(file_pairs(ENV).unwrap(), "[]", &Own::default()).err().unwrap(), ["'settings.json': not a valid settings file: expected an object"]);
}
