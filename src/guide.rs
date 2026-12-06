// Guide for a project's agent: `GUIDE.md` (what Electron is, project files, index) + one `docs/guide/` file per topic, packed and printed by topic.
// `electron guide` prints `GUIDE.md`, `electron guide <topic>` one topic, `electron guide all` everything. `docs/internal/` (Electron internals, indexed by `AGENTS.md`) is never packed.

use crate::constant::{COMMAND_GUIDE_ALL, GUIDE_INDEX_HEADING, GUIDE_TOPIC_SEPARATOR};

pub const GUIDE: &str = include_str!("../GUIDE.md");

// In index order (a test holds them equal).
const TOPIC: [(&str, &str); 24] = [
    ("start", include_str!("../docs/guide/start.md")),
    ("settings", include_str!("../docs/guide/settings.md")),
    ("schema", include_str!("../docs/guide/schema.md")),
    ("meta", include_str!("../docs/guide/meta.md")),
    ("access", include_str!("../docs/guide/access.md")),
    ("routes", include_str!("../docs/guide/routes.md")),
    ("sql", include_str!("../docs/guide/sql.md")),
    ("code", include_str!("../docs/guide/code.md")),
    ("inputs", include_str!("../docs/guide/inputs.md")),
    ("read", include_str!("../docs/guide/read.md")),
    ("relation", include_str!("../docs/guide/relation.md")),
    ("group", include_str!("../docs/guide/group.md")),
    ("write", include_str!("../docs/guide/write.md")),
    ("users", include_str!("../docs/guide/users.md")),
    ("messages", include_str!("../docs/guide/messages.md")),
    ("cache", include_str!("../docs/guide/cache.md")),
    ("rate-limit", include_str!("../docs/guide/rate-limit.md")),
    ("static", include_str!("../docs/guide/static.md")),
    ("pgweb", include_str!("../docs/guide/pgweb.md")),
    ("security", include_str!("../docs/guide/security.md")),
    ("deploy", include_str!("../docs/guide/deploy.md")),
    ("upgrade", include_str!("../docs/guide/upgrade.md")),
    ("test", include_str!("../docs/guide/test.md")),
    ("errors", include_str!("../docs/guide/errors.md")),
];

pub struct Topic {
    pub name: &'static str,
    // `docs/guide/<name>.md`
    pub text: &'static str,
}

// Each index line's topic name and description.
fn index() -> Vec<(&'static str, &'static str)> {
    let lines = GUIDE.split_once(GUIDE_INDEX_HEADING).map_or("", |(_, index)| index);
    lines.lines().map(|line| line.split_once(GUIDE_TOPIC_SEPARATOR).unwrap_or((line, ""))).collect()
}

pub fn topics() -> Vec<Topic> {
    index().into_iter().map(|(name, _)| Topic { name, text: TOPIC.iter().find(|(packed, _)| *packed == name).map_or("", |(_, text)| text) }).collect()
}

// From the head's file table (`| `api.json`
// ... (`routes`) |`); a folder row (`sql/`) covers its files. None: not in the table.
pub fn file_topic(file: &str) -> Option<&'static str> {
    GUIDE.lines().filter_map(|row| row.strip_prefix("| `")).find_map(|row| {
        let (names, holds) = row.split_once(" | ")?;
        let is_named = names.split(", ").map(|name| name.trim_matches('`')).any(|name| name == file || (name.ends_with('/') && file.starts_with(name) && file.len() > name.len()));
        let topic = holds.rsplit_once("(`")?.1.split_once("`)")?.0;
        is_named.then_some(topic)
    })
}

// Or why the word is not a topic.
pub fn text(word: Option<&str>) -> Result<String, String> {
    let topics = topics();
    let version = env!("CARGO_PKG_VERSION");
    match word {
        None => Ok(format!("{}\n\nElectron {version}", GUIDE.trim_end())),
        Some(COMMAND_GUIDE_ALL) => {
            let all: Vec<&str> = std::iter::once(GUIDE).chain(topics.iter().map(|topic| topic.text)).map(str::trim_end).collect();
            Ok(format!("{}\n\nElectron {version}", all.join("\n\n")))
        }
        Some(word) => match topics.iter().find(|topic| topic.name == word) {
            Some(topic) => Ok(format!("{}\n\nElectron {version}", topic.text.trim_end())),
            None => Err(format!("'{word}' is not a topic of the guide: {}, or {COMMAND_GUIDE_ALL}", topics.iter().map(|topic| topic.name).collect::<Vec<_>>().join(", "))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `electron guide` with no topic is read before anything else: ~625 tokens
    const GUIDE_INDEX_BYTES_MAX: usize = 2600;
    // `AGENTS.md` is read whole by every agent changing Electron: rules and index only, the rest in `docs/`
    const AGENTS_WORDS_MAX: usize = 1500;
    // `docs/internal/<name>.md — <line>`
    const AGENTS_INDEX_PREFIX: &str = "docs/internal/";
    // `docs/` folders by reader: a project's agent (packed) and one changing Electron
    const DOCS_GUIDE: &str = "guide";
    const DOCS_INTERNAL: &str = "internal";
    const DOCS_ENDING: &str = ".md";

    fn root() -> &'static std::path::Path {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    // file name (no `.md`) and description
    fn agents_index(agents: &str) -> Vec<(String, String)> {
        agents.lines().filter_map(|line| line.strip_prefix(AGENTS_INDEX_PREFIX)).filter_map(|line| line.split_once(GUIDE_TOPIC_SEPARATOR)).map(|(file, line)| (file.trim_end_matches(DOCS_ENDING).to_string(), line.to_string())).collect()
    }

    // `<name> — <line>`: short lowercase name, once; its packed file `docs/<name>.md` starts with `# <name>`
    #[test]
    fn every_topic_heading_parses() {
        let topics = topics();
        assert!(topics.len() >= 20, "{} topics", topics.len());
        assert_eq!(topics.iter().map(|topic| topic.name).collect::<Vec<_>>(), TOPIC.iter().map(|(name, _)| *name).collect::<Vec<_>>(), "the packed topics are the index, in its order");
        let mut names: Vec<&str> = Vec::new();
        for (topic, (_, line)) in topics.iter().zip(index()) {
            let name = topic.name;
            assert!(!name.is_empty() && name.len() <= 12 && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-') && name != COMMAND_GUIDE_ALL, "topic '{name}'");
            assert!(!line.is_empty() && !line.ends_with('.'), "topic '{name}': '{line}'");
            assert!(topic.text.starts_with(&format!("# {name}\n")), "docs/guide/{name}.md does not start with '# {name}'");
            assert!(!names.contains(&name), "topic '{name}' twice");
            names.push(name);
        }
    }

    // no topic: `GUIDE.md`, short enough to read first; a topic: its file; all: every one in order
    #[test]
    fn the_index_lists_every_topic_and_stays_short() {
        let index = text(None).unwrap();
        assert!(index.len() <= GUIDE_INDEX_BYTES_MAX, "`electron guide` prints {} bytes, more than {GUIDE_INDEX_BYTES_MAX}", index.len());
        assert!(index.starts_with(GUIDE.trim_end()));
        let all = text(Some(COMMAND_GUIDE_ALL)).unwrap();
        assert!(all.starts_with(GUIDE.trim_end()));
        let mut at = 0;
        for topic in topics() {
            assert!(text(Some(topic.name)).unwrap().starts_with(topic.text.trim_end()));
            at += all[at..].find(topic.text.trim_end()).unwrap_or_else(|| panic!("`electron guide all` lacks '{}' in its place", topic.name));
        }
        assert!(text(Some("nothing")).unwrap_err().starts_with("'nothing' is not a topic of the guide: start, settings,"));
    }

    // `docs/` holds only `guide/` (exactly GUIDE.md's topics) and `internal/` (exactly AGENTS.md's list); each starts with `# <name>`
    #[test]
    fn every_doc_is_in_its_folder_and_listed() {
        let names = |folder: &str| -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(root().join("docs").join(folder)).unwrap().map(|entry| {
                let file = entry.unwrap().file_name().to_string_lossy().to_string();
                let name = file.strip_suffix(DOCS_ENDING).unwrap_or_else(|| panic!("docs/{folder}/{file} is not a .md file")).to_string();
                let text = std::fs::read_to_string(root().join("docs").join(folder).join(&file)).unwrap();
                assert!(text.starts_with(&format!("# {name}\n")), "docs/{folder}/{file} does not start with '# {name}'");
                name
            }).collect();
            names.sort();
            names
        };
        let mut top: Vec<String> = std::fs::read_dir(root().join("docs")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().to_string()).collect();
        top.sort();
        assert_eq!(top, [DOCS_GUIDE, DOCS_INTERNAL], "docs/ holds only guide/ and internal/");
        let mut guide: Vec<String> = index().into_iter().map(|(name, _)| name.to_string()).collect();
        guide.sort();
        assert_eq!(names(DOCS_GUIDE), guide, "docs/guide/ is exactly the topics of GUIDE.md");
        let agents = std::fs::read_to_string(root().join("AGENTS.md")).unwrap();
        let internal = agents_index(&agents);
        assert!(internal.len() >= 10, "AGENTS.md lists {} files of docs/internal/", internal.len());
        let mut listed: Vec<String> = internal.iter().map(|(name, _)| name.clone()).collect();
        listed.sort();
        assert_eq!(names(DOCS_INTERNAL), listed, "docs/internal/ is exactly what AGENTS.md lists");
        for (name, line) in &internal {
            assert!(!line.is_empty() && !line.ends_with('.'), "AGENTS.md: docs/internal/{name}.md: '{line}'");
        }
    }

    #[test]
    fn agents_stays_short() {
        let words = std::fs::read_to_string(root().join("AGENTS.md")).unwrap().split_whitespace().count();
        assert!(words <= AGENTS_WORDS_MAX, "AGENTS.md holds {words} words, more than {AGENTS_WORDS_MAX}: move a subject to docs/internal/");
    }

    // every `electron guide <topic>` in docs, code and tests names a real topic
    #[test]
    fn every_pointer_names_a_topic() {
        let names: Vec<&str> = topics().iter().map(|topic| topic.name).collect();
        let mut files: Vec<std::path::PathBuf> = ["GUIDE.md", "AGENTS.md", "README.md"].iter().map(|name| root().join(name)).collect();
        let mut folders = vec![root().join("docs"), root().join("src"), root().join("tests")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() { folders.push(path) } else { files.push(path) }
            }
        }
        let mut wrong = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            for (at, _) in text.match_indices("electron guide ") {
                let word: String = text[at + "electron guide ".len()..].chars().take_while(|letter| letter.is_ascii_lowercase() || *letter == '-').collect();
                if !word.is_empty() && word != COMMAND_GUIDE_ALL && !names.contains(&word.as_str()) {
                    wrong.push(format!("{}: {word}", file.display()));
                }
            }
        }
        assert!(wrong.is_empty(), "pointers to no topic: {wrong:?}");
    }
}
