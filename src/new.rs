// `electron new <folder> [--postgres-url <url>]`: a project of files only, made in a new folder and
// ready to start (`electron guide start`): `.env` with the eight settings (its two secrets
// generated, never printed), the four JSON files empty and `tests.json` with one test, all in
// `electron format` layout, the project's `AGENTS.md`, `.gitignore` and the `Dockerfile` of the
// guide's topic `deploy` at this version. Nothing is written into a folder that holds anything.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use serde_json::json;

use crate::constant::{ACCESS_FILE, API_FILE, CORS_ORIGIN_NONE, ENV_FILE, META_FILE, NEW_POSTGRES_SERVER, NEW_ROOT_USER_PASSWORD_BYTES, NEW_TOKEN_SECRET_KEY_BYTES, POSTGRES_NAME_LENGTH_MAX, ROUTE_FOLDER, SCHEMA_FILE, SIGNUP_ROLE_NONE, STATIC_FOLDER, TESTS_FILE};
use crate::format::{layout, Layout};
use crate::load::{KEY_CORS_ORIGIN, KEY_IS_BEHIND_PROXY, KEY_IS_READ_ONLY, KEY_POSTGRES_URL, KEY_ROOT_PAGE, KEY_ROOT_USER_PASSWORD, KEY_SIGNUP_ROLE, KEY_TOKEN_SECRET_KEY};

// the line a project's AGENTS.md holds (`electron guide start` shows it; a test holds the two equal)
pub const AGENTS_LINE: &str = "Run `electron guide` and read the topics you need. After editing a JSON file run `electron format`, then `electron test`.";
const AGENTS_FILE: &str = "AGENTS.md";
const GITIGNORE_FILE: &str = ".gitignore";
const DOCKER_FILE: &str = "Dockerfile";
// what `/` shows in a new project: the API page, where its routes are tried
const NEW_ROOT_PAGE: &str = crate::router::openapi::PAGE_NAME;
// the guide's topic whose first `dockerfile` block is a files-only project's image
const DEPLOY_TOPIC: &str = "deploy";
const DOCKERFILE_BLOCK: &str = "```dockerfile\n";
const DOCKERFILE_TAG: &str = "--tag v";
// what makes the local database, among the next commands
const CREATEDB: &str = "createdb";

// What was made: the folder as named, the files written in order, and the database to make first
// when `.env` names the local one after the folder.
pub struct Made {
    pub folder: String,
    pub files: Vec<&'static str>,
    pub database: Option<String>,
}

// The folder made and its files written, or why not.
pub fn run(folder: &str, postgres_url: Option<&str>) -> Result<Made, String> {
    let path = std::path::Path::new(folder);
    if path.exists() {
        let is_empty = std::fs::read_dir(path).map(|mut entries| entries.next().is_none()).map_err(|error| format!("'{folder}' is no folder to make a project in ({error}): name a new one"))?;
        if !is_empty {
            return Err(format!("'{folder}' is not empty: a project is made in a new folder (or an empty one), so nothing there is overwritten"));
        }
    }
    let (postgres_url, database) = match postgres_url {
        Some(url) => (url_checked(url)?, None),
        None => {
            let database = database_name(path)?;
            (format!("{NEW_POSTGRES_SERVER}/{database}"), Some(database))
        }
    };
    let files = files(&postgres_url, &secret(NEW_TOKEN_SECRET_KEY_BYTES), &secret(NEW_ROOT_USER_PASSWORD_BYTES));
    std::fs::create_dir_all(path).map_err(|error| format!("'{folder}' cannot be made: {error}"))?;
    for (name, text) in &files {
        write(&path.join(name), text, *name == ENV_FILE).map_err(|error| format!("'{folder}/{name}' cannot be written: {error}"))?;
    }
    Ok(Made { folder: folder.to_string(), files: files.into_iter().map(|(name, _)| name).collect(), database })
}

// `.env` is read by its owner only (on Unix): it holds the project's two secrets
fn write(path: &std::path::Path, text: &str, is_secret: bool) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if is_secret {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = is_secret;
    std::io::Write::write_all(&mut options.open(path)?, text.as_bytes())
}

// A URL given: one line of `.env`, a Postgres URL naming its database (the start checks the rest)
fn url_checked(url: &str) -> Result<String, String> {
    let named = url.split_once('?').map_or(url, |(address, _)| address).split_once("://").filter(|(scheme, _)| ["postgres", "postgresql"].contains(scheme)).and_then(|(_, rest)| rest.split_once('/')).is_some_and(|(_, database)| !database.is_empty());
    if !named || url.contains(char::is_whitespace) {
        return Err(format!("'{}' must be a Postgres URL naming its database, on one line (postgres://user:password@host:5432/database)", crate::constant::COMMAND_NEW_POSTGRES_URL));
    }
    Ok(url.to_string())
}

// The local database named after the folder's last name: lowercase letters, digits and `_` (any
// other character becomes `_`), starting with a letter, at most a Postgres name long.
fn database_name(path: &std::path::Path) -> Result<String, String> {
    let last = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let name: String = last.chars().map(|letter| if letter.is_ascii_alphanumeric() { letter.to_ascii_lowercase() } else { '_' }).collect();
    if !name.starts_with(|letter: char| letter.is_ascii_lowercase()) || name.len() > POSTGRES_NAME_LENGTH_MAX {
        return Err(format!("'{last}' names no local database (a letter first, at most {POSTGRES_NAME_LENGTH_MAX} characters): name the folder so, or give '{}' with its database", crate::constant::COMMAND_NEW_POSTGRES_URL));
    }
    Ok(name)
}

// so many random bytes from the system's generator, as hex
fn secret(bytes: usize) -> String {
    let mut random = vec![0u8; bytes];
    OsRng.fill_bytes(&mut random);
    random.iter().map(|byte| format!("{byte:02x}")).collect()
}

// Every file of a new project, by name, in the order written and listed.
fn files(postgres_url: &str, token_secret_key: &str, root_user_password: &str) -> Vec<(&'static str, String)> {
    let env = [
        (KEY_POSTGRES_URL, postgres_url),
        (KEY_TOKEN_SECRET_KEY, token_secret_key),
        (KEY_ROOT_USER_PASSWORD, root_user_password),
        (KEY_IS_READ_ONLY, "false"),
        (KEY_SIGNUP_ROLE, SIGNUP_ROLE_NONE),
        (KEY_IS_BEHIND_PROXY, "false"),
        (KEY_CORS_ORIGIN, CORS_ORIGIN_NONE),
        (KEY_ROOT_PAGE, NEW_ROOT_PAGE),
    ];
    let laid = |text: &str, kind: Layout| layout(text, kind).expect("an empty project's file is laid out");
    // one test, so `electron test` runs at once: the server answers, its database reached
    let tests = json!({"user": {}, "test": {"the server answers": [{"as": null, "call": "GET /health", "query": {}, "body": null, "status": 200, "answer": {"message": "ok"}, "keep": {}}]}});
    vec![
        (ENV_FILE, env.iter().map(|(key, value)| format!("{key}={value}\n")).collect()),
        (SCHEMA_FILE, laid(crate::core::EMPTY_SCHEMA, Layout::Schema)),
        (META_FILE, laid(crate::core::EMPTY_META, Layout::Meta)),
        (API_FILE, laid(crate::core::EMPTY_API, Layout::Routes)),
        (ACCESS_FILE, laid(crate::core::EMPTY_ACCESS, Layout::Routes)),
        (TESTS_FILE, laid(&tests.to_string(), Layout::Tests)),
        (AGENTS_FILE, format!("{AGENTS_LINE}\n")),
        (GITIGNORE_FILE, format!("{ENV_FILE}\n")),
        (DOCKER_FILE, dockerfile()),
    ]
}

// The guide's files-only image at this program's version, without the `COPY` of `sql/` and
// `static/`, which a new project does not have (a `COPY` of a missing folder fails the build).
fn dockerfile() -> String {
    let topic = crate::guide::topics().into_iter().find(|topic| topic.name == DEPLOY_TOPIC).expect("the guide has the topic deploy");
    let block = topic.text.split(DOCKERFILE_BLOCK).nth(1).and_then(|rest| rest.split("```").next()).expect("the topic deploy shows a files-only Dockerfile");
    let missing = [ROUTE_FOLDER, STATIC_FOLDER].map(|folder| format!("COPY {folder} ./{folder}"));
    block.lines().filter(|line| !missing.iter().any(|copy| copy == line)).map(|line| match line.split_once(DOCKERFILE_TAG) {
        Some((before, after)) => format!("{before}{DOCKERFILE_TAG}{}{}\n", env!("CARGO_PKG_VERSION"), after.find(' ').map_or("", |at| &after[at..])),
        None => format!("{line}\n"),
    }).collect()
}

// What a person runs next, in the new folder.
pub fn next(made: &Made) -> Vec<String> {
    let mut next = vec![format!("cd {}", made.folder)];
    next.extend(made.database.iter().map(|database| format!("{CREATEDB} {database}")));
    next.push(format!("electron {}", crate::constant::COMMAND_SCHEMA_PLAN));
    next.push("electron".to_string());
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written() -> Vec<(&'static str, String)> {
        files("postgresql://localhost/demo", &secret(NEW_TOKEN_SECRET_KEY_BYTES), &secret(NEW_ROOT_USER_PASSWORD_BYTES))
    }

    // the `.env` written is one a start accepts as it is: every key, each value in its rule
    #[test]
    fn the_settings_written_are_accepted_by_a_start() {
        let files = written();
        let env = &files.iter().find(|(name, _)| *name == ENV_FILE).unwrap().1;
        let config = crate::load::settings_checked(env).expect("the new project's .env is accepted");
        assert_eq!(env.lines().map(|line| line.split_once('=').unwrap().0).collect::<Vec<_>>(), crate::load::KEYS);
        assert_eq!((config.config_postgres_url.as_str(), config.config_signup_role.as_str(), config.config_cors_origin.as_str(), config.config_root_page.as_str(), config.config_is_read_only, config.config_is_behind_proxy), ("postgresql://localhost/demo", "none", "none", "api", false, false));
        assert!(config.config_token_secret_key.len() >= crate::constant::TOKEN_SECRET_KEY_LENGTH_MIN && config.config_root_user_password.len() >= crate::constant::ROOT_USER_PASSWORD_LENGTH_MIN);
        assert!(config.config_token_secret_key.bytes().all(|byte| byte.is_ascii_hexdigit()));
        // generated for each project: never the same twice
        assert_ne!(secret(NEW_TOKEN_SECRET_KEY_BYTES), secret(NEW_TOKEN_SECRET_KEY_BYTES));
    }

    // the JSON files are what a project starts from, in layout; tests.json is one `electron test` reads
    #[test]
    fn the_json_files_are_empty_and_in_layout() {
        let files = written();
        let text = |file: &str| files.iter().find(|(name, _)| *name == file).unwrap().1.clone();
        for (file, kind) in crate::format::FILES {
            assert_eq!(layout(&text(file), kind).unwrap(), text(file), "{file}");
        }
        assert_eq!(text(API_FILE), "{}\n");
        assert_eq!(text(SCHEMA_FILE), "{\n  \"extension\": [],\n  \"table\": {},\n  \"extend\": {},\n  \"sql\": {}\n}\n");
        assert_eq!(layout(&text(TESTS_FILE), Layout::Tests).unwrap(), text(TESTS_FILE));
        let api = crate::load::api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).unwrap().0;
        assert_eq!(crate::test::parse_count(&text(TESTS_FILE), &api), Ok((0, 1)));
        assert_eq!(files.iter().map(|(name, _)| *name).collect::<Vec<_>>(), [".env", "schema.json", "meta.json", "api.json", "access.json", "tests.json", "AGENTS.md", ".gitignore", "Dockerfile"]);
        assert_eq!(text(GITIGNORE_FILE), ".env\n");
    }

    // the image is the guide's, at this version, less the folders a new project has not
    #[test]
    fn the_dockerfile_is_the_guides_at_this_version() {
        let file = dockerfile();
        assert!(file.contains(&format!(" --tag v{} --root /out electron\n", env!("CARGO_PKG_VERSION"))), "{file}");
        assert!(file.starts_with("FROM rust:1 AS build\n") && file.ends_with("CMD [\"electron\"]\n") && file.contains("COPY schema.json meta.json api.json access.json ./\n"), "{file}");
        assert!(!file.contains("COPY sql") && !file.contains("COPY static"), "{file}");
    }

    // the guide's start topic shows the line a new project's AGENTS.md holds
    #[test]
    fn the_guide_shows_the_agents_line() {
        let start = crate::guide::text(Some("start")).unwrap();
        assert!(start.contains(AGENTS_LINE), "the start topic does not show: {AGENTS_LINE}");
    }

    #[test]
    fn a_local_database_is_named_after_the_folder() {
        assert_eq!(database_name(std::path::Path::new("../work/My-Shop")), Ok("my_shop".to_string()));
        assert!(database_name(std::path::Path::new("2shop")).unwrap_err().starts_with("'2shop' names no local database"));
        assert!(database_name(std::path::Path::new(&"a".repeat(64))).is_err());
        assert!(url_checked("postgres://u:p@db.example.com:5432/shop?sslmode=require").is_ok());
        assert!(url_checked("postgres://localhost").is_err() && url_checked("mysql://localhost/x").is_err() && url_checked("postgres://localhost/x\nconfig_root_page=none").is_err());
    }
}
