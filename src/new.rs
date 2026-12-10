// `electron new <folder> [--postgres-url <url>]`: files-only project, ready to start (`electron guide start`): `.env` (the three secrets, two generated, never printed), `settings.json` empty (`{}`: every setting at Electron's default), empty JSON files and `tests.json` with one test in `electron format` layout, `AGENTS.md`, `.gitignore`, the `deploy` topic's `Dockerfile` at this version and its `.dockerignore`.
// Never writes into a non-empty folder.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use serde_json::json;

use crate::constant::{API_FILE, ENV_FILE, SETTINGS_FILE, NEW_POSTGRES_SERVER, NEW_ROOT_USER_PASSWORD_BYTES, NEW_TOKEN_SECRET_KEY_BYTES, POSTGRES_NAME_LENGTH_MAX, SCHEMA_FILE, TESTS_FILE};
use crate::format::{layout, Layout};
use crate::load::{KEY_POSTGRES_URL, KEY_ROOT_USER_PASSWORD, KEY_TOKEN_SECRET_KEY};

// `electron guide start` shows it; a test holds the two equal
pub const AGENTS_LINE: &str = "Run `electron guide` and read the topics you need. After editing a JSON file run `electron format`, then `electron test`.";
const AGENTS_FILE: &str = "AGENTS.md";
const GITIGNORE_FILE: &str = ".gitignore";
const DOCKER_FILE: &str = "Dockerfile";
// what the image leaves out of the folder it copies: the secrets, and Git's own
const DOCKER_IGNORE_FILE: &str = ".dockerignore";
const DOCKER_IGNORED: [&str; 2] = [ENV_FILE, ".git"];
// the API page, where routes are tried
// its first `dockerfile` block is a files-only project's image
const DEPLOY_TOPIC: &str = "deploy";
const DOCKERFILE_BLOCK: &str = "```dockerfile\n";
const DOCKERFILE_TAG: &str = "--tag v";
const CREATEDB: &str = "createdb";

// `database`: to create first when `.env` names the local one after the folder
pub struct Made {
    pub folder: String,
    pub files: Vec<&'static str>,
    pub database: Option<String>,
}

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
    laid(path, folder, &files)?;
    Ok(Made { folder: folder.to_string(), files: files.into_iter().map(|(name, _)| name).collect(), database })
}

// Every file written, or none: a write that fails takes back what this run wrote (and the folder, if it made it), so a rerun
// finds the folder as it was, not "not empty".
fn laid(path: &std::path::Path, folder: &str, files: &[(&str, String)]) -> Result<(), String> {
    let is_made = !path.exists();
    std::fs::create_dir_all(path).map_err(|error| format!("'{folder}' cannot be made: {error}"))?;
    for (position, (name, text)) in files.iter().enumerate() {
        if let Err(error) = write(&path.join(name), text, *name == ENV_FILE) {
            for (written, _) in &files[..position] {
                let _ = std::fs::remove_file(path.join(written));
            }
            if is_made {
                let _ = std::fs::remove_dir(path);
            }
            return Err(format!("'{folder}/{name}' cannot be written: {error}"));
        }
    }
    Ok(())
}

// owner-only on Unix: `.env` holds the two secrets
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

// one `.env` line naming a database (the start checks the rest)
fn url_checked(url: &str) -> Result<String, String> {
    let named = url.split_once('?').map_or(url, |(address, _)| address).split_once("://").filter(|(scheme, _)| ["postgres", "postgresql"].contains(scheme)).and_then(|(_, rest)| rest.split_once('/')).is_some_and(|(_, database)| !database.is_empty());
    if !named || url.contains(char::is_whitespace) {
        return Err(format!("'{}' must be a Postgres URL naming its database, on one line (postgres://user:password@host:5432/database)", crate::constant::COMMAND_NEW_POSTGRES_URL));
    }
    Ok(url.to_string())
}

// from the folder's last name: lowercase, digits, `_` (others become `_`), starts with a letter, at most a Postgres name long.
// Named as the folder is (`.`, `..`, `shop/`): the full path read first
fn database_name(path: &std::path::Path) -> Result<String, String> {
    let full = path.canonicalize().or_else(|_| std::path::absolute(path)).unwrap_or_else(|_| path.to_path_buf());
    let last = full.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let name: String = last.chars().map(|letter| if letter.is_ascii_alphanumeric() { letter.to_ascii_lowercase() } else { '_' }).collect();
    if !name.starts_with(|letter: char| letter.is_ascii_lowercase()) || name.len() > POSTGRES_NAME_LENGTH_MAX {
        return Err(format!("'{last}' names no local database (a letter first, at most {POSTGRES_NAME_LENGTH_MAX} characters): name the folder so, or give '{}' with its database", crate::constant::COMMAND_NEW_POSTGRES_URL));
    }
    Ok(name)
}

// hex of system-random bytes
fn secret(bytes: usize) -> String {
    let mut random = vec![0u8; bytes];
    OsRng.fill_bytes(&mut random);
    random.iter().map(|byte| format!("{byte:02x}")).collect()
}

// in write and list order
fn files(postgres_url: &str, token_secret_key: &str, root_user_password: &str) -> Vec<(&'static str, String)> {
    let env = [(KEY_POSTGRES_URL, postgres_url), (KEY_TOKEN_SECRET_KEY, token_secret_key), (KEY_ROOT_USER_PASSWORD, root_user_password)];
    // only what is not Electron's default: nothing
    let settings = json!({});
    let laid = |text: &str, kind: Layout| layout(text, kind).expect("an empty project's file is laid out");
    // so `electron test` runs at once
    let tests = json!({"test": {"the server answers": [{"call": "GET /health", "status": 200, "answer": {"message": "ok"}}]}});
    vec![
        (ENV_FILE, env.iter().map(|(key, value)| format!("{key}={value}\n")).collect()),
        (SETTINGS_FILE, laid(&settings.to_string(), Layout::Settings)),
        (SCHEMA_FILE, laid(crate::core::EMPTY_SCHEMA, Layout::Schema)),
        (API_FILE, laid(crate::core::EMPTY_API, Layout::Routes)),
        (TESTS_FILE, laid(&tests.to_string(), Layout::Tests)),
        (AGENTS_FILE, format!("{AGENTS_LINE}\n")),
        (GITIGNORE_FILE, format!("{ENV_FILE}\n")),
        (DOCKER_FILE, dockerfile()),
        (DOCKER_IGNORE_FILE, DOCKER_IGNORED.iter().map(|name| format!("{name}\n")).collect()),
    ]
}

// the topic's files-only image, at this version
fn dockerfile() -> String {
    let topic = crate::guide::topics().into_iter().find(|topic| topic.name == DEPLOY_TOPIC).expect("the guide has the topic deploy");
    let block = topic.text.split(DOCKERFILE_BLOCK).nth(1).and_then(|rest| rest.split("```").next()).expect("the topic deploy shows a files-only Dockerfile");
    block.lines().map(|line| match line.split_once(DOCKERFILE_TAG) {
        Some((before, after)) => format!("{before}{DOCKERFILE_TAG}{}{}\n", env!("CARGO_PKG_VERSION"), after.find(' ').map_or("", |at| &after[at..])),
        None => format!("{line}\n"),
    }).collect()
}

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

    // a write failing midway leaves no half-made folder
    #[test]
    fn a_failed_write_takes_back_what_it_wrote() {
        let folder = std::env::temp_dir().join(format!("electron_new_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let files = [("a.json", "{}".to_string()), ("missing/b.json", "{}".to_string())];
        assert!(laid(&folder, "shop", &files).unwrap_err().starts_with("'shop/missing/b.json' cannot be written: "));
        assert!(!folder.exists());
        std::fs::create_dir_all(&folder).unwrap();
        assert!(laid(&folder, "shop", &files).is_err());
        assert!(folder.exists() && std::fs::read_dir(&folder).unwrap().next().is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    fn written() -> Vec<(&'static str, String)> {
        files("postgresql://localhost/demo", &secret(NEW_TOKEN_SECRET_KEY_BYTES), &secret(NEW_ROOT_USER_PASSWORD_BYTES))
    }

    // the `.env` written is accepted by a start as is
    #[test]
    fn the_settings_written_are_accepted_by_a_start() {
        let files = written();
        let env = &files.iter().find(|(name, _)| *name == ENV_FILE).unwrap().1;
        let settings = &files.iter().find(|(name, _)| *name == SETTINGS_FILE).unwrap().1;
        let config = crate::load::settings_checked(env, settings, &crate::load::Own::default()).expect("the new project's .env and settings.json are accepted");
        assert_eq!(layout(settings, Layout::Settings).unwrap(), *settings);
        assert_eq!(env.lines().map(|line| line.split_once('=').unwrap().0).collect::<Vec<_>>(), crate::load::KEYS);
        assert_eq!((config.config_postgres_url.as_str(), config.signup_role.as_slice(), config.cors_origin.as_slice(), config.root_page.as_deref(), config.timezone.as_str(), config.is_read_only, config.is_behind_proxy), ("postgresql://localhost/demo", &[][..], &[][..], Some("api"), "UTC", false, false));
        assert!(config.config_token_secret_key.len() >= crate::constant::TOKEN_SECRET_KEY_LENGTH_MIN && config.config_root_user_password.len() >= crate::constant::PASSWORD_LENGTH_MIN);
        assert!(config.config_token_secret_key.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(secret(NEW_TOKEN_SECRET_KEY_BYTES), secret(NEW_TOKEN_SECRET_KEY_BYTES));
    }

    #[test]
    fn the_json_files_are_empty_and_in_layout() {
        let files = written();
        let text = |file: &str| files.iter().find(|(name, _)| *name == file).unwrap().1.clone();
        for (file, kind) in crate::format::FILES {
            assert_eq!(layout(&text(file), kind).unwrap(), text(file), "{file}");
        }
        assert_eq!(text(API_FILE), "{}\n");
        assert_eq!(text(SCHEMA_FILE), "{\n  \"extension\": [],\n  \"table\": {},\n  \"sql\": {},\n  \"message\": {}\n}\n");
        assert_eq!(layout(&text(TESTS_FILE), Layout::Tests).unwrap(), text(TESTS_FILE));
        let api = crate::load::api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).unwrap().0;
        assert_eq!(crate::test::parse_count(&text(TESTS_FILE), &api), Ok((0, 1)));
        assert_eq!(files.iter().map(|(name, _)| *name).collect::<Vec<_>>(), [".env", "settings.json", "schema.json", "api.json", "tests.json", "AGENTS.md", ".gitignore", "Dockerfile", ".dockerignore"]);
        assert_eq!((text(GITIGNORE_FILE).as_str(), text(DOCKER_IGNORE_FILE).as_str()), (".env\n", ".env\n.git\n"));
    }

    #[test]
    fn the_dockerfile_is_the_guides_at_this_version() {
        let file = dockerfile();
        assert!(file.contains(&format!(" --tag v{} --root /out electron\n", env!("CARGO_PKG_VERSION"))), "{file}");
        // the whole folder, `sql/` and `static/` too once made
        assert!(file.starts_with("FROM rust:1 AS build\n") && file.ends_with("COPY . ./\nCMD [\"electron\"]\n"), "{file}");
    }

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
        // the folder it is run in, or above: its own name
        let here = std::env::current_dir().unwrap();
        let named = |path: &std::path::Path| path.file_name().unwrap().to_str().unwrap().to_lowercase().replace(|letter: char| !letter.is_ascii_alphanumeric(), "_");
        assert_eq!(database_name(std::path::Path::new(".")), Ok(named(&here)));
        assert_eq!(database_name(std::path::Path::new("./")), Ok(named(&here)));
        assert_eq!(database_name(std::path::Path::new("..")), Ok(named(here.parent().unwrap())));
        assert!(url_checked("postgres://u:p@db.example.com:5432/shop?sslmode=require").is_ok());
        assert!(url_checked("postgres://localhost").is_err() && url_checked("mysql://localhost/x").is_err() && url_checked("postgres://localhost/x\nroot_page=none").is_err());
    }
}
