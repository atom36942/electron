// `api.json` read: laid on Electron's (`core::api`), each entry a route checked alone and all together; `access` split out by route
// for `access::read`.

use crate::constant::{ACCESS_KEY, API_METHOD, CACHE_TTL_SEC_MAX, RATE_LIMIT_WINDOW_SEC_MAX, ROOT_USER_ROLE};
use crate::router::middleware::{Api, Entry, UserCheckMode};

// whether one address matches both an Electron route and a project key (fixed parts, `{table}`, `{id}`, and `{*path}` any rest)
fn answers(route: &str, key: &str) -> bool {
    let (Some((method, pattern)), Some((key_method, path))) = (route.split_once(' '), key.split_once(' ')) else { return false };
    let (pattern, path): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), path.split('/').collect());
    let rest = |parts: &[&str]| parts.last().is_some_and(|last| last.starts_with("{*"));
    let is_length_matched = pattern.len() == path.len() || (rest(&pattern) && path.len() >= pattern.len()) || (rest(&path) && pattern.len() >= path.len());
    method == key_method && is_length_matched && pattern.iter().zip(&path).all(|(part, given)| part.starts_with('{') || given.starts_with('{') || part == given)
}

// api.json laid on Electron's; each entry a route: work = statement or registered function (Electron's or the project's `code`), input = what a caller sends. Electron's keys are its routes; others the project's; served in file order, Electron's first.
// `access`: object on exactly the `access::ROUTE` routes, split out by route for `access::read`; `null` elsewhere (a copy, `core`, takes one too).
pub fn api_read(project: &str, electron: &[String], code: &[String]) -> Result<(Api, Vec<crate::function::route::Written>, crate::function::access::Reach), Vec<String>> {
    let whole = crate::core::api(project)?;
    let entries: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&whole).map_err(|error| vec![format!("not a valid api file: {error}")])?;
    let core_keys = crate::core::api_keys();
    let mut api = Api::new();
    let mut route = Vec::new();
    let mut reach = crate::function::access::Reach::new();
    let mut errors = Vec::new();
    // each alone, so an error names its route
    for (key, mut value) in entries {
        let is_own = !core_keys.contains(&key);
        // an address an Electron route answers (`/my/object-read/task` = `/my/object-read/{table}`) would bypass that route's `access`
        if let Some(taken) = core_keys.iter().filter(|_| is_own).find(|route| answers(route, &key)) {
            errors.push(format!("'{key}': Electron's route '{taken}' answers this path: a route of the project's own needs a path of its own"));
            continue;
        }
        // a project's own route says something with every key; on Electron's, a key written replaces its value, `false` and `null` too
        if is_own {
            let found = value.as_object().into_iter().flatten().filter(|(name, value)| *name != ACCESS_KEY && crate::core::is_nothing(value)).map(|(name, _)| name);
            errors.extend(found.map(|name| format!("'{key}': '{name}' says nothing (null, false, [] or {{}}): leave it out, a missing key means nothing ('electron format' does it)")));
        }
        if let Some(core) = value.get(CORE_KEY).and_then(serde_json::Value::as_str).map(str::to_string) {
            errors.extend(copied(&key, &core, is_own, &mut value));
        }
        match (value.as_object_mut().and_then(|entry| entry.remove(ACCESS_KEY)), crate::function::access::route(&key).is_some()) {
            (Some(serde_json::Value::Object(rule)), true) => drop(reach.insert(key.clone(), serde_json::Value::Object(rule))),
            (Some(_), true) => errors.push(format!("'{key}': '{ACCESS_KEY}' is an object on this route, the tables it reaches: {{}} for none (see 'electron guide access')")),
            (None, true) => errors.push(format!("'{key}': missing field `{ACCESS_KEY}`, the tables the route reaches: {{}} for none (see 'electron guide access')")),
            (None, false) => {}
            (Some(_), false) if is_own => errors.push(format!("'{key}': '{ACCESS_KEY}' is only on Electron's routes that reach tables through it; a route of the project's own reaches tables through its statement or code: leave it out (see 'electron guide access')")),
            (Some(_), false) => errors.push(format!("'{key}': '{ACCESS_KEY}' is only on a route that reaches tables through it: leave it out (see 'electron guide access')")),
        }
        let mut value = crate::core::without_nothing_keys(value);
        // a cache or rate limit is kept in this server's memory unless written "redis"
        for kept in KEPT_KEY {
            if let Some(serde_json::Value::Object(fields)) = value.get_mut(kept).filter(|fields| fields.get(MODE_KEY).and_then(serde_json::Value::as_str) == Some(MODE_MEMORY)) {
                fields.shift_remove(MODE_KEY);
                errors.push(format!("'{key}': {kept} \"{MODE_KEY}\": \"{MODE_MEMORY}\" says nothing (kept in this server's memory unless written \"redis\"): leave it out ('electron format' does it)"));
            }
        }
        // a token is checked by the token alone unless written "postgres"
        if value.get("user_check_mode").and_then(serde_json::Value::as_str) == Some("token") {
            errors.push(format!("'{key}': \"user_check_mode\": \"token\" says nothing (a route with a token checks it so unless written \"postgres\"): leave it out ('electron format' does it)"));
        }
        let entry = serde_json::from_value::<Entry>(value).map(|mut entry| {
            if !entry.is_public && entry.user_check_mode.is_none() {
                entry.user_check_mode = Some(UserCheckMode::Token);
            }
            entry
        });
        match entry.map(|entry| crate::function::route::written(&key, entry, !is_own)) {
            Ok(Ok(written)) => {
                api.insert(key, written.entry.clone());
                route.push(written);
            }
            Ok(Err(problems)) => errors.extend(problems),
            Err(error) if is_own => errors.push(format!("'{key}': is not a route of Electron's, so it is the project's own, an entry whole: {error}")),
            Err(error) => errors.push(format!("'{key}': {error}")),
        }
    }
    errors.extend(crate::function::route::together(&route, electron, code, &crate::core::statement_names()));
    errors.extend(api_check(&api));
    if errors.is_empty() { Ok((api, route, reach)) } else { Err(errors) }
}

// A copy (`core`): a route of the project's own path and id doing the work of one of Electron's object routes, with the
// entry's own access, role, permission, limits and check. Its work and input are the copied route's (laid in here), its path
// values that route's in its order; registered so every lookup by key finds it (`access::copy_add`).
const CORE_KEY: &str = "core";
const COPY_TAKEN_KEY: [&str; 5] = ["sql", "code", "input", "is_one_row", "body_mb"];

fn copied(key: &str, core: &str, is_own: bool, value: &mut serde_json::Value) -> Vec<String> {
    if !is_own {
        return vec![format!("'{key}': '{CORE_KEY}' is only on a route of the project's own: it copies one of Electron's routes under another path")];
    }
    let mut errors: Vec<String> = COPY_TAKEN_KEY.iter().filter(|taken| value.get(**taken).is_some()).map(|taken| format!("'{key}': a copy takes its work and input from '{core}': leave '{taken}' out")).collect();
    if let Err(error) = crate::function::access::copy_add(key, core) {
        errors.push(error);
        return errors;
    }
    let values = |route: &str| -> (String, Vec<String>) {
        let (method, path) = route.split_once(' ').unwrap_or_default();
        (method.to_string(), path.split('/').filter_map(|part| part.strip_prefix('{')?.strip_suffix('}')).map(str::to_string).collect())
    };
    let ((method, braces), (core_method, core_braces)) = (values(key), values(core));
    if method != core_method {
        errors.push(format!("'{key}': a copy is a {core_method} route, as '{core}' is"));
    }
    if braces != core_braces {
        errors.push(format!("'{key}': a copy's path holds the values of '{core}''s, in its order: {}", core_braces.iter().map(|name| format!("{{{name}}}")).collect::<Vec<_>>().join(", ")));
    }
    let electron: serde_json::Map<String, serde_json::Value> = serde_json::from_str(crate::core::API).expect("Electron's api.json is an object");
    if let (Some(copied), Some(entry)) = (electron.get(core), value.as_object_mut()) {
        for taken in ["code", "input"] {
            if let Some(work) = copied.get(taken) {
                entry.insert(taken.to_string(), work.clone());
            }
        }
    }
    errors
}

// the entry keys that say where they are kept (`mode`); the value said by leaving it out
pub const KEPT_KEY: [&str; 2] = ["cache", "rate_limit"];
pub const MODE_KEY: &str = "mode";
pub const MODE_MEMORY: &str = "memory";

// path tiers that need a token, whatever route is under them; `/admin` also an admin (`api_check`)
const TOKEN_TIER: [&str; 3] = ["/private", MY_TIER, ADMIN_TIER];
const ADMIN_TIER: &str = "/admin";
const MY_TIER: &str = "/my";
const CACHE_METHOD: &str = "GET"; // an answer kept is one that changes nothing

fn is_in_tier(path: &str, tier: &str) -> bool {
    path.strip_prefix(tier).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn api_check(api: &Api) -> Vec<String> {
    let mut errors = Vec::new();
    for (key, entry) in api {
        let path = key.split_once(' ').map_or("", |(_, path)| path);
        // a tier's name is a promise to whoever reads the path: held, not left to each entry
        if let Some(tier) = TOKEN_TIER.iter().find(|tier| is_in_tier(path, tier)).filter(|_| entry.is_public) {
            errors.push(format!("'{key}': a {tier} route needs a token: is_public is only for a path outside {}", TOKEN_TIER.join(", ")));
        }
        // a copy keeps its tier's promise: a token where the route it copies needs one; an /admin one only for whom it names
        if let Some(core) = &entry.core {
            let core_path = core.split_once(' ').map_or("", |(_, path)| path);
            if entry.is_public && TOKEN_TIER.iter().any(|tier| is_in_tier(core_path, tier)) {
                errors.push(format!("'{key}': a copy of '{core}' needs a token, as it does: leave is_public out"));
            }
            if is_in_tier(core_path, ADMIN_TIER) && !entry.is_permission && entry.role.is_none() {
                errors.push(format!("'{key}': a copy of an {ADMIN_TIER} route is for whom its entry names: is_permission true (a user holding the copy's id), or role (\"role\": [3])"));
            }
            if is_in_tier(core_path, ADMIN_TIER) && entry.user_check_mode != Some(UserCheckMode::Postgres) {
                errors.push(format!("'{key}': a copy of an {ADMIN_TIER} route reads its caller's row on every call: write \"user_check_mode\": \"postgres\" (a role or permission taken away stops at once, on every server)"));
            }
            if is_in_tier(core_path, MY_TIER) && entry.cache.is_some_and(|cache| !cache.is_per_user) {
                errors.push(format!("'{key}': a copy of a /my route answers the caller's own data, so cache is_per_user must be true"));
            }
        }
        if is_in_tier(path, ADMIN_TIER) && !entry.is_public && !entry.is_permission && entry.role.as_deref() != Some(&[ROOT_USER_ROLE]) {
            errors.push(format!("'{key}': an {ADMIN_TIER} route is for admins: is_permission true (a user holding the route's id), or role [{ROOT_USER_ROLE}] (the root user alone)"));
        }
        let is_key_valid = key.split_once(' ').is_some_and(|(method, path)| API_METHOD.contains(&method) && path.starts_with('/'));
        if !is_key_valid {
            errors.push(format!("'{key}': a key is a method ({}), a space and a path starting with /", API_METHOD.join(", ")));
        }
        if entry.id < 1 {
            errors.push(format!("'{key}': id must be 1 to {}", i16::MAX));
        }
        if let Some((earlier, _)) = api.iter().take_while(|(other, _)| *other != key).find(|(_, other)| other.id == entry.id) {
            errors.push(format!("'{key}': id {} is already used by '{earlier}'", entry.id));
        }
        if entry.role.as_ref().is_some_and(Vec::is_empty) {
            errors.push(format!("'{key}': role is left out (any role) or a list of at least one role"));
        }
        if entry.is_public && (entry.role.is_some() || entry.is_permission || entry.user_check_mode.is_some()) {
            errors.push(format!("'{key}': is_public, so role, is_permission and user_check_mode are left out"));
        }
        if let Some(cache) = entry.cache {
            let method = key.split_once(' ').map_or("", |(method, _)| method);
            if method != CACHE_METHOD {
                errors.push(format!("'{key}': cache is only for a GET route"));
            }
            if cache.ttl_sec == 0 || cache.ttl_sec > CACHE_TTL_SEC_MAX {
                errors.push(format!("'{key}': cache ttl_sec must be 1 to {CACHE_TTL_SEC_MAX}"));
            }
            if cache.is_per_user && entry.is_public {
                errors.push(format!("'{key}': cache is_per_user is true, so the route cannot be is_public (without a token there is no user)"));
            }
            if !cache.is_per_user && is_in_tier(path, MY_TIER) {
                errors.push(format!("'{key}': a /my route answers the caller's own data, so cache is_per_user must be true"));
            }
            if crate::function::access::route(key).is_some_and(|route| route.work == crate::function::access::Work::Export) {
                errors.push(format!("'{key}': cache on an export: a download is never kept; leave it out"));
            }
            // it writes the caller's `last_active_at`: a kept answer would skip that
            if key == crate::function::access::MY_PROFILE {
                errors.push(format!("'{key}': cache on a route that writes (last_active_at): a kept answer would skip the write; leave it out"));
            }
            // a kept answer is served before the route, so the check would not run
            if entry.check_sql.is_some() {
                errors.push(format!("'{key}': cache and check_sql on one route: a kept answer is served without the check; leave one out"));
            }
        }
        if entry.is_permission && entry.user_check_mode == Some(UserCheckMode::Token) {
            errors.push(format!("'{key}': is_permission is true, so user_check_mode must be postgres (a permission taken away must stop at once)"));
        }
        if entry.rate_limit.is_some_and(|rate_limit| rate_limit.limit == 0 || rate_limit.window_sec == 0) {
            errors.push(format!("'{key}': rate_limit needs limit and window_sec of 1 or more"));
        }
        if entry.rate_limit.is_some_and(|rate_limit| rate_limit.window_sec > RATE_LIMIT_WINDOW_SEC_MAX) {
            errors.push(format!("'{key}': rate_limit window_sec is at most {RATE_LIMIT_WINDOW_SEC_MAX} (31 days)"));
        }
    }
    errors
}

// empty project's api.json on Electron's: for other files' tests
#[cfg(test)]
pub fn repo_routes() -> Vec<crate::function::route::Written> {
    api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).expect("the empty project's api.json is accepted").1
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn api(text: &str) -> Vec<String> {
        let entries: BTreeMap<String, Entry> = serde_json::from_str(text).unwrap();
        api_check(&entries)
    }

    #[test]
    fn api_whose_keys_agree_passes() {
        let text = r#"{"GET /": {"id": 1, "is_public": true, "code": "a"}, "POST /a/{name}": {"id": 2, "is_public": true, "is_off": true, "rate_limit": {"limit": 5, "window_sec": 60}, "code": "a"}}"#;
        assert!(api(text).is_empty());
    }

    #[test]
    fn api_problems_are_all_reported() {
        let text = r#"{
            "GET /a": {"id": 1, "is_public": true},
            "GET /b": {"id": 1, "is_public": true, "rate_limit": {"limit": 0, "window_sec": 60}},
            "FETCH /c": {"id": 0, "is_public": true}
        }"#;
        assert_eq!(api(text), [
            "'FETCH /c': a key is a method (GET, POST, PUT, DELETE), a space and a path starting with /",
            "'FETCH /c': id must be 1 to 32767",
            "'GET /b': id 1 is already used by 'GET /a'",
            "'GET /b': rate_limit needs limit and window_sec of 1 or more",
        ]);
    }

    #[test]
    fn api_rate_window_is_at_most_a_month() {
        let entry = |sec: u64| format!(r#"{{"GET /a": {{"id": 1, "is_public": true, "rate_limit": {{"limit": 1, "window_sec": {sec}}}, "code": "a"}}}}"#);
        assert!(api(&entry(RATE_LIMIT_WINDOW_SEC_MAX)).is_empty());
        assert_eq!(api(&entry(u64::MAX)), [format!("'GET /a': rate_limit window_sec is at most {RATE_LIMIT_WINDOW_SEC_MAX} (31 days)")]);
    }

    #[test]
    fn api_token_keys_must_agree() {
        let entry = |id: i16, keys: &str| format!(r#""GET /{id}": {{"id": {id}, {keys}}}"#);
        let text = format!("{{{}}}", [
            entry(1, r#""role": [2], "is_permission": true, "user_check_mode": "postgres""#),
            entry(2, r#""user_check_mode": "token""#),
            entry(3, r#""is_public": true, "role": [2]"#),
            entry(4, r#""role": []"#),
            entry(5, r#""is_permission": true, "user_check_mode": "token""#),
        ].join(", "));
        assert_eq!(api(&text), [
            "'GET /3': is_public, so role, is_permission and user_check_mode are left out",
            "'GET /4': role is left out (any role) or a list of at least one role",
            "'GET /5': is_permission is true, so user_check_mode must be postgres (a permission taken away must stop at once)",
        ]);
    }

    // /private, /my and /admin need a token; /admin an admin too: a permission, or the root user's role alone
    #[test]
    fn a_tier_holds_what_its_name_says() {
        let text = format!("{{{}}}", [
            ("/private/a", r#", "is_public": true"#),
            ("/my", r#", "is_public": true"#),
            ("/admin/report", r#", "is_public": true"#),
            ("/admin/reports", r#", "role": [1, 2]"#),
            ("/admin/b", ""),
            ("/admin/okay", r#", "role": [1]"#),
            ("/admin/held", r#", "is_permission": true, "user_check_mode": "postgres""#),
            ("/administrator", r#", "is_public": true"#),
            ("/myself", r#", "is_public": true"#),
        ].iter().enumerate().map(|(id, (path, keys))| format!(r#""GET {path}": {{"id": {}, "code": "a"{keys}}}"#, id + 1)).collect::<Vec<_>>().join(", "));
        assert_eq!(api(&text), [
            "'GET /admin/b': an /admin route is for admins: is_permission true (a user holding the route's id), or role [1] (the root user alone)",
            "'GET /admin/report': a /admin route needs a token: is_public is only for a path outside /private, /my, /admin",
            "'GET /admin/reports': an /admin route is for admins: is_permission true (a user holding the route's id), or role [1] (the root user alone)",
            "'GET /my': a /my route needs a token: is_public is only for a path outside /private, /my, /admin",
            "'GET /private/a': a /private route needs a token: is_public is only for a path outside /private, /my, /admin",
        ]);
        // Electron's own: a project's change that would open one is refused the same way
        let refused = api_read(r#"{"GET /admin/user-read": {"is_permission": false}, "GET /my/profile": {"is_public": true}}"#, &crate::router::electron_names(), &[]).err().unwrap().join("; ");
        assert!(refused.contains("'GET /admin/user-read': an /admin route is for admins") && refused.contains("'GET /my/profile': a /my route needs a token"), "{refused}");
    }

    // a kept answer is served before the route: its check would not run
    #[test]
    fn a_cached_route_has_no_check() {
        let text = r#"{"GET /a": {"id": 1, "cache": {"ttl_sec": 10, "is_per_user": true}, "check_sql": "a_check", "code": "a"}}"#;
        assert_eq!(api(text), ["'GET /a': cache and check_sql on one route: a kept answer is served without the check; leave one out"]);
        // a download is never kept: cache on an export says nothing
        let refused = api_read(r#"{"GET /my/object-export/{table}": {"cache": {"ttl_sec": 60, "is_per_user": true}}}"#, &crate::router::electron_names(), &[]).err().unwrap();
        assert_eq!(refused, ["'GET /my/object-export/{table}': cache on an export: a download is never kept; leave it out"]);
        let refused = api_read(r#"{"GET /my/profile": {"cache": {"ttl_sec": 60, "is_per_user": true}}}"#, &crate::router::electron_names(), &[]).err().unwrap();
        assert_eq!(refused, ["'GET /my/profile': cache on a route that writes (last_active_at): a kept answer would skip the write; leave it out"]);
    }

    #[test]
    fn every_my_route_needs_a_token() {
        let entries = api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).unwrap().0;
        for (key, entry) in entries.iter().filter(|(key, _)| key.split_once(' ').is_some_and(|(_, path)| path.starts_with("/my/"))) {
            assert!(!entry.is_public, "{key}");
        }
    }

    // both files' routes, Electron's first, in written order; every conflict named
    #[test]
    fn a_projects_routes_are_read_beside_electrons() {
        let electron = crate::router::electron_names();
        let own = |work: &str| format!(r#"{{"id": 1000, "is_public": true, {work}}}"#);
        let sql = own(r#""sql": "a""#);
        let Ok((api, route, _)) = api_read(&format!(r#"{{"GET /health": {{"is_off": true}}, "GET /public/user-read": {{"is_off": false}}, "GET /task/{{id}}": {}}}"#, own(r#""sql": "task", "input": {"id": {"datatype": "bigint"}}, "is_one_row": true"#)), &electron, &[]) else { panic!("the file is accepted") };
        assert!(api.len() == crate::core::api_keys().len() + 1 && route.len() == api.len() && api["GET /health"].is_off && !api["GET /public/user-read"].is_off && api["GET /task/{id}"].id == 1000);
        assert!(route[0].route.key == "GET /" && route[0].route.is_core && route.last().is_some_and(|last| last.route.key == "GET /task/{id}" && !last.route.is_core));
        let refused = |text: &str, code: &[String]| api_read(text, &electron, code).err().expect("the file is refused").join("; ");
        // a path that may be an Electron address, whichever side has the part to fill in
        assert!(refused(&format!(r#"{{"GET /my/object-read/task": {sql}}}"#), &[]).contains("'GET /my/object-read/task': Electron's route 'GET /my/object-read/{table}' answers this path"));
        assert!(refused(&format!(r#"{{"GET /my/{{thing}}": {sql}}}"#), &[]).contains("'GET /my/{thing}': Electron's route 'GET /my/profile' answers this path"));
        assert!(refused(&format!(r#"{{"GET /{{anything}}": {sql}}}"#), &[]).contains("'GET /{anything}': Electron's route 'GET /' answers this path"));
        // `{*path}` takes every part left, so a deeper path is the same address
        assert!(answers("GET /static/{*path}", "GET /static/css/app.css") && answers("GET /files/{*rest}", "GET /files/a/b/c") && answers("GET /files/a/b", "GET /files/{*rest}"));
        assert!(!answers("GET /static/{*path}", "GET /static") && !answers("GET /static/{*path}", "POST /static/a") && !answers("GET /static/{*path}", "GET /other/a/b"));
        // an own entry: no work, a key that says nothing, an unknown key; an Electron route's work and input
        assert!(refused(r#"{"GET /nothing": {"id": 1000, "is_public": true}}"#, &[]).contains("'GET /nothing': is not a route of Electron's, so it is the project's own, and a route's work is sql"));
        assert_eq!(refused(r#"{"GET /said": {"id": 1000, "is_public": true, "sql": "a", "is_off": false, "role": null, "input": {}}}"#, &[]), "'GET /said': 'is_off' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it); 'GET /said': 'role' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it); 'GET /said': 'input' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)");
        assert!(refused(r#"{"GET /odd": {"id": 1000, "is_token": true, "sql": "a"}}"#, &[]).contains("'GET /odd': is not a route of Electron's, so it is the project's own, an entry whole: unknown field `is_token`"));
        assert!(refused(r#"{"GET /health": {"sql": "health"}}"#, &[]).contains("'GET /health': 'sql' is not written on a route of Electron's: its work is Electron's own"));
        assert!(refused(r#"{"POST /login": {"input": {}}}"#, &[]).contains("'POST /login': 'input' is not written on a route of Electron's: its work is Electron's own"));
        // an Electron statement route is not the project's to rewrite; a same-named file in the folder is the project's own
        assert!(refused(r#"{"POST /my/message-send": {"sql": "mine"}}"#, &[]).contains("'POST /my/message-send': 'sql' is not written on a route of Electron's: its work is Electron's own"));
        assert!(api_read(&format!(r#"{{"POST /note/send": {}}}"#, own(r#""sql": "my_message_send", "is_one_row": true"#)), &electron, &[]).is_ok());
        // closed loop: each entry names a registered route, each registered is named
        let code = own(r#""code": "report_import""#);
        assert!(refused(&format!(r#"{{"POST /report/import": {code}}}"#), &[]).contains("code 'report_import' is not a route of this program"));
        assert!(api_read(&format!(r#"{{"POST /report/import": {code}}}"#), &electron, &["report_import".to_string()]).is_ok());
        assert!(refused(&format!(r#"{{"POST /report/import": {}}}"#, own(r#""code": "report_import", "is_one_row": true"#)), &["report_import".to_string()]).contains("is_one_row is only on a route in SQL"));
        assert_eq!(refused("{}", &["report_import".to_string()]), "code route 'report_import' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry");
        // an Electron name is not the project's: served only by its own program's function
        assert!(refused(&format!(r#"{{"POST /report/import": {}}}"#, code.replace("report_import", "login")), &[]).contains("code 'login' is not a route of this program"));
        // Electron's loop holds the same way
        let fewer: Vec<String> = electron.iter().filter(|name| *name != "health").cloned().collect();
        assert_eq!(api_read("{}", &fewer, &[]).err().unwrap(), ["'GET /health': code 'health' is not a function of Electron's: router/mod.rs registers each by its name"]);
        let more: Vec<String> = electron.iter().cloned().chain(["nothing".to_string()]).collect();
        assert_eq!(api_read("{}", &more, &[]).err().unwrap(), ["Electron's function 'nothing' is registered (router/mod.rs) and no entry of its api.json names it: a route is served only with its entry"]);
    }

    // `access` exactly on table routes: Electron's entry writes it, a project's replaces it whole, refused elsewhere
    #[test]
    fn access_is_written_on_exactly_the_routes_that_reach_tables() {
        let electron = crate::router::electron_names();
        let (_, _, reach) = api_read("{}", &electron, &[]).unwrap();
        assert_eq!(reach.keys().map(String::as_str).collect::<Vec<_>>().len(), crate::function::access::ROUTE.len());
        assert!(crate::function::access::ROUTE.iter().all(|route| reach.contains_key(route.key)));
        let (_, _, reach) = api_read(r#"{"GET /my/profile": {"access": {"users": {"blocked_column": ["password", "mobile"]}}}}"#, &electron, &[]).unwrap();
        assert_eq!(reach["GET /my/profile"], serde_json::json!({"users": {"blocked_column": ["password", "mobile"]}}));
        // only there: elsewhere left out, on Electron's and a project's routes
        let own = |access: &str| format!(r#"{{"id": 1000, "is_public": true, "sql": "a"{access}}}"#);
        assert_eq!(api_read(&format!(r#"{{"GET /health": {{"access": {{}}}}, "GET /my/profile": {{"access": null}}, "GET /mine": {}}}"#, own(r#", "access": {}"#)), &electron, &[]).err().unwrap()[..3], [
            "'GET /health': 'access' is only on a route that reaches tables through it: leave it out (see 'electron guide access')",
            "'GET /my/profile': 'access' is an object on this route, the tables it reaches: {} for none (see 'electron guide access')",
            "'GET /mine': 'access' is only on Electron's routes that reach tables through it; a route of the project's own reaches tables through its statement or code: leave it out (see 'electron guide access')",
        ]);
        assert!(api_read(&format!(r#"{{"GET /yours": {}}}"#, own("")), &electron, &[]).err().is_none_or(|errors| !errors.iter().any(|error| error.contains("access"))));
    }

    // A copy (`core`): Electron's object route's work and input under the project's own path, id and checks; its access
    // whole (no default reach), its tier's promise kept.
    #[test]
    fn a_copy_of_an_electron_route_does_its_work_with_its_own_entry() {
        let electron = crate::router::electron_names();
        let copy = |key: &str, entry: &str| api_read(&format!(r#"{{"{key}": {entry}}}"#, ), &electron, &[]);
        let Ok((api, route, reach)) = copy("GET /stock/object-read/{table}", r#"{"id": 1010, "core": "GET /admin/object-read/{table}", "is_permission": true, "user_check_mode": "postgres", "access": {"product": {}}}"#) else { panic!("the copy is accepted") };
        let copied = route.iter().find(|written| written.route.key == "GET /stock/object-read/{table}").unwrap();
        assert!(matches!(&copied.work, crate::function::route::Work::Code(name) if name == "admin_object_read") && !copied.route.is_core && copied.route.core.as_deref() == Some("GET /admin/object-read/{table}"));
        assert_eq!(copied.route.input.taken.iter().map(|taken| taken.name.as_str()).collect::<Vec<_>>(), route.iter().find(|written| written.route.key == "GET /admin/object-read/{table}").unwrap().route.input.taken.iter().map(|taken| taken.name.as_str()).collect::<Vec<_>>());
        assert!(api["GET /stock/object-read/{table}"].core.is_some() && reach["GET /stock/object-read/{table}"] == serde_json::json!({"product": {}}));
        let route = crate::function::access::route("GET /stock/object-read/{table}").expect("a copy is found by its key");
        assert!(route.is_copy() && route.tier == crate::function::access::Tier::Admin && !crate::function::access::is_admin_object(route.key) && crate::function::access::follows(route.key).is_none());
        let refused = |key: &str, entry: &str| copy(key, entry).err().expect("the copy is refused");
        // a user read too: staff list colleagues by the columns written
        let Ok((_, _, reach)) = copy("GET /staff/user-read", r#"{"id": 1011, "core": "GET /admin/user-read", "role": [3], "user_check_mode": "postgres", "access": {"users": {"allowed_column": ["id", "name"]}}}"#) else { panic!("a copy of a user read is accepted") };
        assert_eq!(reach["GET /staff/user-read"], serde_json::json!({"users": {"allowed_column": ["id", "name"]}}));
        assert_eq!(refused("GET /stock/profile", r#"{"id": 1011, "core": "GET /my/profile", "access": {"users": {"blocked_column": ["password", "session"]}}}"#)[0], "'GET /stock/profile': core 'GET /my/profile' is not one of Electron's object routes or user reads, which a copy takes: GET /public/user-read, GET /public/object-read/{table}, GET /public/object-group/{table}, GET /public/object-export/{table}, POST /public/object-create/{table}, GET /private/user-read, GET /private/object-read/{table}, GET /private/object-group/{table}, GET /private/object-export/{table}, GET /my/object-read/{table}, GET /my/object-group/{table}, GET /my/object-export/{table}, POST /my/object-create/{table}, PUT /my/object-update/{table}, PUT /my/object-deactivate/{table}, PUT /my/object-activate/{table}, DELETE /my/object-delete/{table}, POST /my/object-import-create/{table}, GET /admin/user-read, GET /admin/object-read/{table}, GET /admin/object-group/{table}, GET /admin/object-export/{table}, POST /admin/object-create/{table}, PUT /admin/object-update/{table}, PUT /admin/object-deactivate/{table}, PUT /admin/object-activate/{table}, DELETE /admin/object-delete/{table}, POST /admin/object-import-create/{table}, PUT /admin/object-import-update/{table}, POST /admin/object-import-delete/{table}");
        assert_eq!(refused("POST /stock/{kind}", r#"{"id": 1012, "core": "GET /admin/object-read/{table}", "role": [3], "sql": "a", "access": {"product": {}}}"#)[..3], [
            "'POST /stock/{kind}': a copy takes its work and input from 'GET /admin/object-read/{table}': leave 'sql' out",
            "'POST /stock/{kind}': a copy is a GET route, as 'GET /admin/object-read/{table}' is",
            "'POST /stock/{kind}': a copy's path holds the values of 'GET /admin/object-read/{table}''s, in its order: {table}",
        ]);
        assert_eq!(refused("GET /stock-open/{table}", r#"{"id": 1013, "core": "GET /admin/object-read/{table}", "user_check_mode": "postgres", "access": {"product": {}}}"#), ["'GET /stock-open/{table}': a copy of an /admin route is for whom its entry names: is_permission true (a user holding the copy's id), or role (\"role\": [3])"]);
        // a role taken away stops an /admin copy at once, as a permission does
        assert_eq!(refused("PUT /stock/object-update/{table}", r#"{"id": 1013, "core": "PUT /admin/object-update/{table}", "role": [3], "access": {"product": {}}}"#), ["'PUT /stock/object-update/{table}': a copy of an /admin route reads its caller's row on every call: write \"user_check_mode\": \"postgres\" (a role or permission taken away stops at once, on every server)"]);
        assert_eq!(refused("GET /mine-open/{table}", r#"{"id": 1014, "core": "GET /my/object-read/{table}", "is_public": true, "access": {"product": {}}}"#), ["'GET /mine-open/{table}': a copy of 'GET /my/object-read/{table}' needs a token, as it does: leave is_public out"]);
        assert_eq!(refused("GET /health", r#"{"core": "GET /admin/object-read/{table}"}"#)[0], "'GET /health': 'core' is only on a route of the project's own: it copies one of Electron's routes under another path");
    }

    #[test]
    fn every_route_of_electrons_names_its_work_and_its_input() {
        let entries: serde_json::Map<String, serde_json::Value> = serde_json::from_str(crate::core::API).unwrap();
        for (key, entry) in &entries {
            assert_eq!(entry.get(ACCESS_KEY).is_some_and(serde_json::Value::is_object), crate::function::access::route(key).is_some(), "{key}: access");
            let is_work_named = if entry["sql"].is_string() { entry.get("code").is_none() } else { entry.get("sql").is_none() && entry["code"].is_string() && entry.get("is_one_row").is_none() };
            assert!(is_work_named && entry.as_object().unwrap().iter().all(|(name, value)| name == ACCESS_KEY || !crate::core::is_nothing(value)), "{key}");
            for (name, taken) in entry.get("input").and_then(serde_json::Value::as_object).into_iter().flatten() {
                // only what the route does not say: is_required true, "in": "query" on a POST or PUT
                assert!(taken["datatype"].is_string() && taken.get("is_required").is_none_or(|required| *required == serde_json::Value::Bool(true)) && taken.get("in").is_none_or(|place| place == "query"), "{key}: {name}");
            }
        }
        // query and body value on one route, open body, file, query string left to the page
        let routes = repo_routes();
        let input = |key: &str| &routes.iter().find(|written| written.route.key == key).expect("the route has its entry").route.input;
        let places = |key: &str| input(key).taken.iter().map(|taken| (taken.name.as_str(), taken.datatype.as_str(), taken.is_required, taken.place)).collect::<Vec<_>>();
        use crate::router::input::{Body, Place};
        assert_eq!(places("PUT /my/object-update/{table}"), [("table", "text", true, Place::Path), ("owner", "text", false, Place::Query)]);
        assert!(input("PUT /my/object-update/{table}").is_open && input("PUT /my/profile-update").is_open && input("POST /signup").is_open && !input("POST /login").is_open);
        assert_eq!(places("POST /login"), [("username", "text", true, Place::Body), ("password", "text", true, Place::Body), ("role", "smallint", true, Place::Body)]);
        assert_eq!(places("PUT /admin/user-permission-update"), [("id", "bigint", true, Place::Body), ("permissions", "integer[]", true, Place::Body)]);
        assert_eq!((places("POST /admin/object-import-create/{table}"), input("POST /admin/object-import-create/{table}").body), (vec![("table", "text", true, Place::Path), ("on_conflict", "text", false, Place::Query), ("file", "file", true, Place::File)], Body::File));
        assert_eq!((input("POST /my/logout").body, input("GET /health").body, input("POST /my/logout").taken.len()), (Body::Json, Body::None, 0));
        for (key, is_query_open) in [("GET /", true), ("GET /page/{name}", true), ("GET /static/{*path}", true), ("GET /health", true), ("GET /info", false), ("GET /admin/user-read", false)] {
            assert_eq!(input(key).is_query_open, is_query_open, "{key}");
        }
    }

    #[test]
    fn the_repo_api_file_matches_the_routes() {
        assert!(api_check(&api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).unwrap().0).is_empty());
        assert_eq!(repo_routes().len(), crate::router::electron_names().len() + crate::core::statement_names().len());
    }
}
