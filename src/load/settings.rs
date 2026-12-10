// `.env` and `settings.json` checked as a start reads them: every key of both, nothing else; the program's own exactly what it
// declares, each value read into its type. All problems at once.

use super::*;

// blank and `#` lines skipped; value = everything after the first `=`, as written
pub(super) fn file_pairs(text: &str) -> Result<Vec<(String, String)>, Vec<String>> {
    let mut pairs = Vec::new();
    let mut errors = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once('=') {
            None => errors.push(format!("{ENV_FILE} line {number}: expected key=value")),
            Some((key, value)) => {
                let (key, value) = (key.trim(), value.trim());
                if value.starts_with('"') || value.starts_with('\'') {
                    errors.push(format!("{ENV_FILE} line {number}: write the value of '{key}' without quotes"));
                } else {
                    pairs.push((key.to_string(), value.to_string()));
                }
            }
        }
    }
    if errors.is_empty() { Ok(pairs) } else { Err(errors) }
}

pub(super) fn environment_pairs() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(key, _)| key.starts_with(ENV_KEY_PREFIX) || key.starts_with(APP_KEY_PREFIX))
        .collect()
}

pub(super) struct Checked {
    pub(super) config: Config,
    pub(super) setting: std::collections::HashMap<String, Held>,
    pub(super) secret: std::collections::HashMap<String, String>,
    pub(super) tuned: Tuned,
    pub(super) tuned_changed: Vec<String>,
    pub(super) job: Vec<Scheduled>,
    // as written; `label` checked against the schema once read
    pub(super) limit: Map<String, Value>,
    pub(super) label: Value,
    pub(super) public: Map<String, Value>,
}

// An object at `at` holding only `keys` (`holds` says what they are), each of `required` among them; each unknown or missing
// key named by its path. Absent (`None`): left out, each required key then missing. Returns its keys (none when it is no object).
fn exactly(value: Option<&Value>, at: &str, keys: &[&str], required: &[&str], holds: &str, errors: &mut Vec<String>) -> Map<String, Value> {
    let missing = |key: &&str| format!("{SETTINGS_FILE}: missing key '{}'", path(at, key));
    let Some(value) = value else {
        errors.extend(required.iter().map(missing));
        return Map::new();
    };
    let Value::Object(map) = value else {
        errors.push(format!("{SETTINGS_FILE}: '{at}' must be an object: {holds}"));
        return Map::new();
    };
    errors.extend(map.keys().filter(|key| !keys.contains(&key.as_str())).map(|key| format!("{SETTINGS_FILE}: unknown key '{}': {holds}", path(at, key))));
    errors.extend(required.iter().filter(|key| !map.contains_key(**key)).map(missing));
    map.clone()
}

// Electron's keys written over its defaults (`default`, in order), then the others as written. A key written at its default,
// or a group written empty, says nothing: refused, named ('electron format' leaves it out).
fn over_default(written: Map<String, Value>, default: &Map<String, Value>, at: &str, is_written: bool, errors: &mut Vec<String>) -> Map<String, Value> {
    if is_written && written.is_empty() {
        errors.push(nothing(at, "{}"));
    }
    for (key, value) in &written {
        if default.get(key) == Some(value) {
            errors.push(nothing(&path(at, key), &format!("Electron's default, {value}")));
        }
    }
    let mut merged: Map<String, Value> = default.iter().map(|(key, value)| (key.clone(), written.get(key).unwrap_or(value).clone())).collect();
    merged.extend(written.into_iter().filter(|(key, _)| !default.contains_key(key)));
    merged
}

fn nothing(at: &str, is: &str) -> String {
    format!("{SETTINGS_FILE}: '{at}' says nothing ({is}): leave it out, a missing key holds Electron's default ('electron format' does it)")
}

// `schedule` of a job entry, read
fn scheduled(entry: &Map<String, Value>, at: &str, errors: &mut Vec<String>) -> Option<(String, Schedule)> {
    match entry.get(SCHEDULE)? {
        Value::String(written) => match Schedule::read(written) {
            Ok(schedule) => Some((written.clone(), schedule)),
            Err(error) => {
                errors.push(format!("'{}': {error}", path(at, SCHEDULE)));
                None
            }
        },
        other => {
            errors.push(format!("'{}': {other} is no schedule: {}", path(at, SCHEDULE), crate::function::job::SCHEDULE_FORMS));
            None
        }
    }
}

fn listed(names: &[&str]) -> String {
    if names.is_empty() { "none".to_string() } else { names.join(", ") }
}

// Every key of both files mandatory, nothing else accepted; the program's own exactly what it declares, each value read
// into its type exactly. All problems at once.
pub(super) fn check(pairs: Vec<(String, String)>, settings: &str, own: &Own) -> Result<Checked, Vec<String>> {
    let mut errors = Vec::new();
    // .env: the three, `config_redis_url` if set, and `app_<name>` for each declared secret
    let secret_key = |name: &String| format!("{APP_KEY_PREFIX}{name}");
    let secret_keys: Vec<String> = own.secret.iter().map(secret_key).collect();
    for (position, (key, _)) in pairs.iter().enumerate() {
        if KEYS.contains(&key.as_str()) || key == KEY_REDIS_URL || secret_keys.contains(key) {
            if pairs[..position].iter().any(|(earlier, _)| earlier == key) {
                errors.push(format!("{ENV_FILE}: key '{key}' is set twice"));
            }
        } else if let Some(name) = key.strip_prefix(APP_KEY_PREFIX) {
            let known = if own.secret.is_empty() { "it declares none (a project with secrets of its own is started by its own program; see 'electron guide code')".to_string() } else { format!("it declares {}", secret_keys.join(", ")) };
            errors.push(format!("{ENV_FILE}: unknown key '{key}': a secret of the project's own is accepted only when its program declares it (.secret(\"{name}\")), and {known}"));
        } else {
            errors.push(format!("{ENV_FILE}: unknown key '{key}': it holds only the secrets {} (each required), {KEY_REDIS_URL} (optional: only for a route whose cache or rate_limit says \"mode\": \"redis\") and the program's declared secrets ({APP_KEY_PREFIX}<name>); every other setting is in {SETTINGS_FILE} (see 'electron guide settings')", KEYS.join(", ")));
        }
    }
    let value = |name: &str| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone()).unwrap_or_default();
    for key in KEYS {
        if value(key).is_empty() {
            errors.push(format!("{ENV_FILE}: missing key '{key}'"));
        }
    }
    for (name, key) in own.secret.iter().zip(&secret_keys) {
        if value(key).is_empty() {
            errors.push(format!("{ENV_FILE}: missing key '{key}': the program declares the secret '{name}'"));
        }
    }
    let postgres_url = value(KEY_POSTGRES_URL);
    if !postgres_url.is_empty() && !postgres_url.starts_with("postgres://") && !postgres_url.starts_with("postgresql://") {
        errors.push(format!("'{KEY_POSTGRES_URL}' must start with postgres:// or postgresql://"));
    }
    let redis_url = Some(value(KEY_REDIS_URL)).filter(|url| !url.is_empty());
    if redis_url.as_ref().is_some_and(|url| !REDIS_URL_SCHEME.iter().any(|scheme| url.starts_with(scheme))) {
        errors.push(format!("'{KEY_REDIS_URL}' must start with {}", REDIS_URL_SCHEME.join(" or ")));
    }
    let token_secret_key = value(KEY_TOKEN_SECRET_KEY);
    let length = token_secret_key.chars().count();
    if length > 0 && length < TOKEN_SECRET_KEY_LENGTH_MIN {
        errors.push(format!("'{KEY_TOKEN_SECRET_KEY}' must be at least {TOKEN_SECRET_KEY_LENGTH_MIN} characters, got {length}"));
    }
    let root_user_password = value(KEY_ROOT_USER_PASSWORD);
    let length = root_user_password.chars().count();
    // every password's length, the root's too
    if length > 0 && !(PASSWORD_LENGTH_MIN..=PASSWORD_LENGTH_MAX).contains(&length) {
        errors.push(format!("'{KEY_ROOT_USER_PASSWORD}' must be {PASSWORD_LENGTH_MIN} to {PASSWORD_LENGTH_MAX} characters, got {length}"));
    }
    // settings.json: the tree, each level exactly its keys
    let file = match crate::core::written(settings, "settings file") {
        Ok(file) => Value::Object(file),
        Err(problems) => {
            errors.extend(named(SETTINGS_FILE, problems));
            return Err(errors);
        }
    };
    // the program's settings: `group.key` (a key of its own in any setting group) or `group` (a group of its own, whole)
    let declared: Vec<(&str, Option<&str>, &String, &Reader)> = own.setting.iter().map(|(name, reader)| match name.split_once('.') {
        Some((group, key)) => (group, Some(key), name, reader),
        None => (name.as_str(), None, name, reader),
    }).collect();
    let mut own_groups: Vec<&str> = Vec::new();
    for (group, _, _, _) in &declared {
        if !GROUP.contains(group) && !own_groups.contains(group) {
            own_groups.push(group);
        }
    }
    let groups: Vec<&str> = GROUP.iter().copied().chain(own_groups.iter().copied()).collect();
    // a key the program declares has no default: a group it declares whole is required here, a key by its group
    let required: Vec<&str> = declared.iter().filter(|(_, key, _, _)| key.is_none()).map(|(group, _, _, _)| *group).collect();
    let top = exactly(Some(&file), "", &groups, &required, &format!("the groups are Electron's ({}) and those the program declares ({})", GROUP.join(", "), listed(&own_groups)), &mut errors);
    let default = settings_default();
    let default_of = |at: &str| default.get(at).and_then(Value::as_object).cloned().unwrap_or_default();
    for group in [LABEL, PUBLIC] {
        if top.get(group).is_some_and(|value| value.as_object().is_some_and(Map::is_empty)) {
            errors.push(nothing(group, "{}"));
        }
    }
    // a setting group: Electron's keys and the program's declared ones; a group of its own: what the program declares
    let mut group_map: std::collections::HashMap<&str, Map<String, Value>> = std::collections::HashMap::new();
    for group in SETTING_GROUP.iter().map(|(group, _)| *group).chain(own_groups.iter().copied()) {
        let own_keys: Vec<&str> = declared.iter().filter(|(of, key, _, _)| *of == group && key.is_some()).filter_map(|(_, key, _, _)| *key).collect();
        if declared.iter().any(|(of, key, _, _)| *of == group && key.is_none()) {
            continue;
        }
        let electron = electron_keys(group);
        let keys: Vec<&str> = electron.iter().copied().chain(own_keys.iter().copied()).collect();
        let holds = if electron.is_empty() {
            format!("it holds exactly the keys the program declares (.setting::<Type>(\"{group}.<key>\")): {}", listed(&own_keys))
        } else {
            format!("{group} holds Electron's {} and the keys the program declares (.setting::<Type>(\"{group}.<key>\")): {}", electron.join(", "), listed(&own_keys))
        };
        let written = exactly(top.get(group), group, &keys, &own_keys, &holds, &mut errors);
        group_map.insert(group, over_default(written, &default_of(group), group, top.get(group).is_some_and(Value::is_object), &mut errors));
    }
    let electron: Vec<&str> = crate::job::names();
    // a job of the project's own in SQL: an entry with `sql`, neither Electron's nor the program's
    let sql_jobs: Vec<String> = top.get(JOB).and_then(Value::as_object).into_iter().flatten().filter(|(name, entry)| entry.get(SQL).is_some() && !electron.contains(&name.as_str()) && !own.job.iter().any(|(own, _)| own == *name)).map(|(name, _)| name.clone()).collect();
    let job_names: Vec<&str> = electron.iter().copied().chain(own.job.iter().map(|(name, _)| name.as_str())).chain(sql_jobs.iter().map(String::as_str)).collect();
    let own_jobs: Vec<&str> = own.job.iter().map(|(name, _)| name.as_str()).collect();
    if top.get(JOB).is_some_and(|value| value.as_object().is_some_and(Map::is_empty)) {
        errors.push(nothing(JOB, "{}"));
    }
    let jobs = exactly(top.get(JOB), JOB, &job_names, &own_jobs, &format!("{JOB} holds Electron's jobs ({}), jobs in SQL (\"{SQL}\": a file of '{ROUTE_FOLDER}') and those the program registers (.job(\"<name>\", run)): {}", electron.join(", "), listed(&own.job.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>())), &mut errors);
    let job_default = default_of(JOB);
    let job_entries: Vec<(String, Map<String, Value>)> = electron.iter().map(|name| {
        let (keys, at) = (job_keys(name), job_path(name));
        if jobs.get(*name).and_then(|entry| entry.get(SQL)).is_some() {
            errors.push(format!("'{}' is Electron's own: its work is Electron's, leave it out", path(&at, SQL)));
        }
        let given = jobs.get(*name).map(|entry| entry.as_object().map_or_else(|| entry.clone(), |entry| Value::Object(entry.iter().filter(|(key, _)| *key != SQL).map(|(key, value)| (key.clone(), value.clone())).collect())));
        let written = exactly(given.as_ref(), &at, &keys, &[], &format!("Electron's job holds {}", keys.iter().filter(|key| **key != SQL).copied().collect::<Vec<_>>().join(", ")), &mut errors);
        let entry_default = job_default.get(*name).and_then(Value::as_object).cloned().unwrap_or_default();
        (at.clone(), over_default(written, &entry_default, &at, jobs.get(*name).is_some_and(Value::is_object), &mut errors))
    }).collect();
    let label = top.get(LABEL).cloned().unwrap_or_else(|| json!({}));
    let public = match top.get(PUBLIC) {
        None => Map::new(),
        Some(Value::Object(public)) => public.clone(),
        Some(other) => {
            errors.push(format!("'{PUBLIC}' must be an object of values pages read ({{}} for none), got {other}"));
            Map::new()
        }
    };
    // each declared setting read into its type
    let mut setting = std::collections::HashMap::new();
    for (group, key, name, reader) in &declared {
        let written = match key {
            Some(key) => group_map.get(group).and_then(|map| map.get(*key)),
            None => top.get(*group),
        };
        if let Some(written) = written {
            match reader(written, name) {
                Ok(held) => drop(setting.insert((*name).clone(), held)),
                Err(problems) => errors.extend(problems),
            }
        }
    }
    let mut job = Vec::new();
    for name in &electron {
        let entry = &job_entries.iter().find(|(at, _)| *at == job_path(name)).expect("every Electron job has its entry").1;
        // in SQL: its values are the entry's tunables (defaults laid in)
        let sql = entry.get(SQL).and_then(Value::as_str).map(|file| SqlJob { name: file.to_string(), is_core: true, values: entry.iter().filter(|(key, _)| *key != SCHEDULE && *key != SQL).map(|(key, value)| (key.clone(), value.clone())).collect() });
        if let Some((schedule_text, schedule)) = scheduled(entry, &job_path(name), &mut errors) {
            job.push(Scheduled { name: name.to_string(), schedule_text, schedule, value: std::sync::Arc::new(()), sql });
        }
    }
    for (name, reader) in own.job {
        let at = job_path(name);
        let Some(written) = jobs.get(name) else { continue };
        let Value::Object(entry) = written else {
            errors.push(format!("{SETTINGS_FILE}: '{at}' must be an object: {{\"{SCHEDULE}\": ...}} and the job's values"));
            continue;
        };
        if !entry.contains_key(SCHEDULE) {
            errors.push(format!("{SETTINGS_FILE}: missing key '{}'", path(&at, SCHEDULE)));
        }
        let rest: Map<String, Value> = entry.iter().filter(|(key, _)| *key != SCHEDULE).map(|(key, value)| (key.clone(), value.clone())).collect();
        // a job without values reads `null`, which `()` is
        let values = if rest.is_empty() { Value::Null } else { Value::Object(rest) };
        let held = reader(&values, &at).map_err(|problems| errors.extend(problems));
        if entry.contains_key(SQL) {
            errors.push(format!("'{}': the program registers this job (.job), so its work is its code: leave 'sql' out, or the .job out", path(&at, SQL)));
        }
        if let (Some((schedule_text, schedule)), Ok(value)) = (scheduled(entry, &at, &mut errors), held) {
            job.push(Scheduled { name: name.clone(), schedule_text, schedule, value, sql: None });
        }
    }
    for name in &sql_jobs {
        let at = job_path(name);
        let Some(Value::Object(entry)) = jobs.get(name) else {
            errors.push(format!("{SETTINGS_FILE}: '{at}' must be an object: {{\"{SCHEDULE}\": ..., \"{SQL}\": ...}} and the values its statement names"));
            continue;
        };
        if !entry.contains_key(SCHEDULE) {
            errors.push(format!("{SETTINGS_FILE}: missing key '{}'", path(&at, SCHEDULE)));
        }
        let file = entry.get(SQL).and_then(Value::as_str).filter(|file| !file.is_empty() && file.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_') && file.starts_with(|letter: char| letter.is_ascii_lowercase()));
        let Some(file) = file else {
            errors.push(format!("'{}' names a file of the folder '{ROUTE_FOLDER}' without its ending, in lowercase letters, digits and _ (\"task_overdue\" is {ROUTE_FOLDER}/task_overdue.sql)", path(&at, SQL)));
            continue;
        };
        let values: Map<String, Value> = entry.iter().filter(|(key, _)| *key != SCHEDULE && *key != SQL).map(|(key, value)| (key.clone(), value.clone())).collect();
        errors.extend(values.iter().filter(|(_, value)| crate::core::is_nothing(value)).map(|(key, _)| nothing(&path(&at, key), "null, false, [] or {}")));
        if let Some((schedule_text, schedule)) = scheduled(entry, &at, &mut errors) {
            job.push(Scheduled { name: name.clone(), schedule_text, schedule, value: std::sync::Arc::new(()), sql: Some(SqlJob { name: file.to_string(), is_core: false, values }) });
        }
    }
    let empty = Map::new();
    let limit = group_map.get(LIMIT).cloned().unwrap_or_default();
    let server = group_map.get(SERVER).unwrap_or(&empty);
    let user = group_map.get(USER).unwrap_or(&empty);
    // Electron's own values, each named by its path
    let mut flag = |key: &str| match server.get(key) {
        Some(Value::Bool(flag)) => *flag,
        None => false,
        Some(other) => {
            errors.push(format!("'{}' must be true or false, got {other}", path(SERVER, key)));
            false
        }
    };
    let (is_behind_proxy, is_read_only, is_pgweb) = (flag(IS_BEHIND_PROXY), flag(IS_READ_ONLY), flag(IS_PGWEB));
    let cors_origin: Vec<String> = match server.get(CORS_ORIGIN) {
        None => Vec::new(),
        Some(written) => match written.as_array().and_then(|items| items.iter().map(|item| item.as_str().map(str::to_string)).collect::<Option<Vec<String>>>()) {
            Some(origins) => {
                if let Err(error) = crate::router::middleware::Cors::read(&origins) {
                    errors.push(format!("'{}' {error}; got {written}", path(SERVER, CORS_ORIGIN)));
                }
                origins
            }
            None => {
                errors.push(format!("'{}' must be a list of texts: [] for none, [\"{CORS_ORIGIN_ANY}\"] for any, or origins; got {written}", path(SERVER, CORS_ORIGIN)));
                Vec::new()
            }
        },
    };
    // a page is checked once the project's are read (`start`)
    let root_page = match server.get(ROOT_PAGE) {
        None | Some(Value::Null) => None,
        Some(Value::String(page)) if !page.is_empty() => Some(page.clone()),
        Some(other) => {
            errors.push(format!("'{}' must be null (no page) or a page's name, got {other}", path(SERVER, ROOT_PAGE)));
            None
        }
    };
    // checked as a zone once Postgres answers (`start`)
    let timezone = match server.get(TIMEZONE) {
        None => String::new(),
        Some(Value::String(zone)) if !zone.is_empty() => zone.clone(),
        Some(other) => {
            errors.push(format!("'{}' must be a time zone's name (UTC, Asia/Kolkata), got {other}", path(SERVER, TIMEZONE)));
            String::new()
        }
    };
    // never the root user's role
    let mut signup_role: Vec<i16> = Vec::new();
    if let Some(written) = user.get(SIGNUP_ROLE) {
        let roles: Option<Vec<i16>> = written.as_array().and_then(|items| items.iter().map(|item| item.as_i64().and_then(|role| i16::try_from(role).ok())).collect());
        match roles {
            Some(roles) if roles.iter().enumerate().all(|(position, role)| *role > ROOT_USER_ROLE && !roles[..position].contains(role)) => signup_role = roles,
            _ => errors.push(format!("'{}' must be a list of roles of {} or more, each once: [] for no signup, [2] or [2, 3]; got {written}", path(USER, SIGNUP_ROLE), ROOT_USER_ROLE + 1)),
        }
    }
    let (mut values, mut tuned_changed) = (Vec::new(), Vec::new());
    for tunable in TUNABLE {
        let Tunable { group: of, name, default, min, max, unit } = *tunable;
        let group = group_map.get(of).or_else(|| job_entries.iter().find(|(at, _)| at == of).map(|(_, entry)| entry));
        let value = match group.and_then(|group| group.get(name)) {
            None => default,
            Some(written) => written.as_u64().filter(|value| (min..=max).contains(value)).unwrap_or_else(|| {
                errors.push(format!("'{}' must be a whole number from {min} to {max} ({unit}), got {written}", path(of, name)));
                default
            }),
        };
        if value != default {
            tuned_changed.push(format!("{}={value} ({unit}; default {default})", path(of, name)));
        }
        values.push(value);
    }
    let tuned = Tuned::new(&values);
    if tuned.read_limit_default > tuned.read_limit_max {
        errors.push(format!("'{}' ({}) must not be more than '{}' ({})", path(LIMIT, READ_LIMIT_DEFAULT), tuned.read_limit_default, path(LIMIT, READ_LIMIT_MAX), tuned.read_limit_max));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let secret = own.secret.iter().zip(&secret_keys).map(|(name, key)| (name.clone(), value(key))).collect();
    Ok(Checked { config: Config {
        config_postgres_url: postgres_url,
        config_token_secret_key: token_secret_key,
        config_root_user_password: root_user_password,
        config_redis_url: redis_url,
        is_behind_proxy,
        cors_origin,
        is_read_only,
        root_page,
        is_pgweb,
        timezone,
        signup_role,
    }, setting, secret, tuned, tuned_changed, job, limit, label, public })
}

// `.env` and `settings.json` read as a start does, with what a program declares: for tests of `electron new` and the guide
#[cfg(test)]
pub fn settings_checked(env: &str, settings: &str, own: &Own) -> Result<Config, Vec<String>> {
    check(file_pairs(env)?, settings, own).map(|checked| checked.config)
}

#[cfg(test)]
mod tests;
