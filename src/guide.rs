// How a project is built on this version, for the agent that builds it: `GUIDE.md` (what Electron
// is, the project's files, the index) and one file per topic in `docs/`, packed in the program and
// printed by topic, so an agent reads only what its task needs. `electron guide` prints `GUIDE.md`,
// `electron guide <topic>` that topic's file, `electron guide all` `GUIDE.md` and every topic.
// The other files of `docs/` are Electron's internals, listed by `AGENTS.md` and never packed.

use crate::constant::{COMMAND_GUIDE_ALL, GUIDE_INDEX_HEADING, GUIDE_TOPIC_SEPARATOR};

pub const GUIDE: &str = include_str!("../GUIDE.md");

// Every topic packed, in the order of the index (a test holds the two equal).
const TOPIC: [(&str, &str); 24] = [
    ("start", include_str!("../docs/start.md")),
    ("settings", include_str!("../docs/settings.md")),
    ("schema", include_str!("../docs/schema.md")),
    ("meta", include_str!("../docs/meta.md")),
    ("access", include_str!("../docs/access.md")),
    ("routes", include_str!("../docs/routes.md")),
    ("sql", include_str!("../docs/sql.md")),
    ("code", include_str!("../docs/code.md")),
    ("inputs", include_str!("../docs/inputs.md")),
    ("read", include_str!("../docs/read.md")),
    ("relation", include_str!("../docs/relation.md")),
    ("group", include_str!("../docs/group.md")),
    ("write", include_str!("../docs/write.md")),
    ("users", include_str!("../docs/users.md")),
    ("messages", include_str!("../docs/messages.md")),
    ("cache", include_str!("../docs/cache.md")),
    ("rate-limit", include_str!("../docs/rate-limit.md")),
    ("static", include_str!("../docs/static.md")),
    ("pgweb", include_str!("../docs/pgweb.md")),
    ("security", include_str!("../docs/security.md")),
    ("deploy", include_str!("../docs/deploy.md")),
    ("upgrade", include_str!("../docs/upgrade.md")),
    ("test", include_str!("../docs/test.md")),
    ("errors", include_str!("../docs/errors.md")),
];

pub struct Topic {
    pub name: &'static str,
    // the whole topic, `docs/<name>.md`
    pub text: &'static str,
}

// The index of `GUIDE.md`: each line's topic name and what it holds.
fn index() -> Vec<(&'static str, &'static str)> {
    let lines = GUIDE.split_once(GUIDE_INDEX_HEADING).map_or("", |(_, index)| index);
    lines.lines().map(|line| line.split_once(GUIDE_TOPIC_SEPARATOR).unwrap_or((line, ""))).collect()
}

// The topics in the index's order, each with its packed file.
pub fn topics() -> Vec<Topic> {
    index().into_iter().map(|(name, _)| Topic { name, text: TOPIC.iter().find(|(packed, _)| *packed == name).map_or("", |(_, text)| text) }).collect()
}

// The topic of a project's file, as the head's table of files says it (`| `api.json` | ... (`routes`) |`);
// a folder's row (`sql/`) holds for every file in it. None for a name that is no file of the table.
pub fn file_topic(file: &str) -> Option<&'static str> {
    GUIDE.lines().filter_map(|row| row.strip_prefix("| `")).find_map(|row| {
        let (names, holds) = row.split_once(" | ")?;
        let is_named = names.split(", ").map(|name| name.trim_matches('`')).any(|name| name == file || (name.ends_with('/') && file.starts_with(name) && file.len() > name.len()));
        let topic = holds.rsplit_once("(`")?.1.split_once("`)")?.0;
        is_named.then_some(topic)
    })
}

// What `electron guide` prints for a word, or why the word is not a topic.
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

    // what `electron guide` with no topic may print: about 625 tokens, read before anything else
    // (2400 until `electron test` added a file row and a topic line)
    const GUIDE_INDEX_BYTES_MAX: usize = 2500;
    // `AGENTS.md` is read whole by every agent changing Electron: the rules and the index, the rest in `docs/`
    const AGENTS_WORDS_MAX: usize = 1500;
    // an index line of `AGENTS.md`: `docs/<name>.md — <line>`
    const AGENTS_INDEX_PREFIX: &str = "docs/";
    const DOCS_ENDING: &str = ".md";

    fn root() -> &'static std::path::Path {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    // `AGENTS.md`'s index: each line's file name (without `.md`) and what it holds
    fn agents_index(agents: &str) -> Vec<(String, String)> {
        agents.lines().filter_map(|line| line.strip_prefix(AGENTS_INDEX_PREFIX)).filter_map(|line| line.split_once(GUIDE_TOPIC_SEPARATOR)).map(|(file, line)| (file.trim_end_matches(DOCS_ENDING).to_string(), line.to_string())).collect()
    }

    // every index line is `<name> — <line>`: a short lowercase name, once, a line saying what it
    // holds, and its packed file `docs/<name>.md`, which starts with the heading `# <name>`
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
            assert!(topic.text.starts_with(&format!("# {name}\n")), "docs/{name}.md does not start with '# {name}'");
            assert!(!names.contains(&name), "topic '{name}' twice");
            names.push(name);
        }
    }

    // `electron guide` prints `GUIDE.md`, short enough to read first; a topic its file; all of them every one in order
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

    // every file of `docs/` is listed by exactly one index (`GUIDE.md` for a topic, `AGENTS.md` for
    // Electron's internals), every index line has its file, and each file starts with `# <name>`
    #[test]
    fn every_doc_is_listed_once() {
        let agents = std::fs::read_to_string(root().join("AGENTS.md")).unwrap();
        let internal = agents_index(&agents);
        assert!(internal.len() >= 10, "AGENTS.md lists {} files of docs/", internal.len());
        let guide: Vec<&str> = index().into_iter().map(|(name, _)| name).collect();
        let mut files: Vec<String> = std::fs::read_dir(root().join("docs")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().to_string()).collect();
        files.sort();
        for file in &files {
            let name = file.strip_suffix(DOCS_ENDING).unwrap_or_else(|| panic!("docs/{file} is not a .md file"));
            let listed = usize::from(guide.contains(&name)) + internal.iter().filter(|(listed, _)| listed == name).count();
            assert_eq!(listed, 1, "docs/{file} is listed {listed} times by GUIDE.md and AGENTS.md together");
            let text = std::fs::read_to_string(root().join("docs").join(file)).unwrap();
            assert!(text.starts_with(&format!("# {name}\n")), "docs/{file} does not start with '# {name}'");
        }
        for name in guide.iter().map(|name| name.to_string()).chain(internal.iter().map(|(name, _)| name.clone())) {
            assert!(files.contains(&format!("{name}{DOCS_ENDING}")), "an index lists docs/{name}.md, which does not exist");
        }
        for (name, line) in &internal {
            assert!(!line.is_empty() && !line.ends_with('.'), "AGENTS.md: docs/{name}.md: '{line}'");
        }
    }

    // AGENTS.md stays short enough to read whole
    #[test]
    fn agents_stays_short() {
        let words = std::fs::read_to_string(root().join("AGENTS.md")).unwrap().split_whitespace().count();
        assert!(words <= AGENTS_WORDS_MAX, "AGENTS.md holds {words} words, more than {AGENTS_WORDS_MAX}: move a subject to docs/");
    }

    // every `electron guide <topic>` written in the docs, the code and the tests names a topic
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
