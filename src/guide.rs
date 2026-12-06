// How a project is built on this version, for the agent that builds it: `GUIDE.md`, packed in the
// program and printed by topic, so an agent reads only what its task needs. Each topic is a
// heading `## <name> — <what it is>`; the text before the first is the head. `electron guide`
// prints the head and one line per topic, `electron guide <topic>` that topic, `electron guide
// all` the whole file.

use crate::constant::{COMMAND_GUIDE_ALL, GUIDE_TOPIC_HEADING, GUIDE_TOPIC_SEPARATOR};

pub const GUIDE: &str = include_str!("../GUIDE.md");

pub struct Topic {
    pub name: &'static str,
    // what the topic holds, in one line: its index line
    pub line: &'static str,
    // the whole topic, its heading included
    pub text: &'static str,
}

// The topics in the guide's order (a test holds every heading to its shape).
pub fn topics() -> Vec<Topic> {
    let mut starts: Vec<usize> = GUIDE.match_indices(GUIDE_TOPIC_HEADING).map(|(at, _)| at + 1).collect();
    starts.push(GUIDE.len());
    starts
        .windows(2)
        .map(|bounds| {
            let text = GUIDE[bounds[0]..bounds[1]].trim_end();
            let heading = text.lines().next().unwrap_or_default().trim_start_matches(GUIDE_TOPIC_HEADING.trim_start());
            let (name, line) = heading.split_once(GUIDE_TOPIC_SEPARATOR).unwrap_or((heading, ""));
            Topic { name, line, text }
        })
        .collect()
}

// The topic of a project's file, as the head's table of files says it (`| `api.json` | ... (`routes`) |`);
// a folder's row (`sql/`) holds for every file in it. None for a name that is no file of the table.
pub fn file_topic(file: &str) -> Option<&'static str> {
    let head = GUIDE.split(GUIDE_TOPIC_HEADING).next().unwrap_or_default();
    head.lines().filter_map(|row| row.strip_prefix("| `")).find_map(|row| {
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
        None => {
            let head = GUIDE.split(GUIDE_TOPIC_HEADING).next().unwrap_or_default().trim_end();
            let index: Vec<String> = topics.iter().map(|topic| format!("{}{GUIDE_TOPIC_SEPARATOR}{}", topic.name, topic.line)).collect();
            Ok(format!("{head}\n\nTopics:\n{}\n\nElectron {version}", index.join("\n")))
        }
        Some(COMMAND_GUIDE_ALL) => Ok(format!("{}\n\nElectron {version}", GUIDE.trim_end())),
        Some(word) => match topics.iter().find(|topic| topic.name == word) {
            Some(topic) => Ok(format!("{}\n\nElectron {version}", topic.text)),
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

    // every heading is `## <name> — <line>`: a short lowercase name, once, and a line saying what it holds
    #[test]
    fn every_topic_heading_parses() {
        let topics = topics();
        assert_eq!(topics.len(), GUIDE.matches(GUIDE_TOPIC_HEADING).count());
        assert!(topics.len() >= 20, "{} topics", topics.len());
        let mut names: Vec<&str> = Vec::new();
        for topic in &topics {
            let name = topic.name;
            assert!(!name.is_empty() && name.len() <= 12 && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-') && name != COMMAND_GUIDE_ALL, "topic '{name}'");
            assert!(!topic.line.is_empty() && !topic.line.ends_with('.') && topic.text.starts_with(&format!("## {name}{GUIDE_TOPIC_SEPARATOR}")), "topic '{name}': '{}'", topic.line);
            assert!(!names.contains(&name), "topic '{name}' twice");
            names.push(name);
        }
    }

    // the index is one line per topic, each the topic's own, and short enough to read first
    #[test]
    fn the_index_lists_every_topic_and_stays_short() {
        let index = text(None).unwrap();
        assert!(index.len() <= GUIDE_INDEX_BYTES_MAX, "`electron guide` prints {} bytes, more than {GUIDE_INDEX_BYTES_MAX}", index.len());
        let lines: Vec<&str> = index.split("\nTopics:\n").nth(1).unwrap().split("\n\n").next().unwrap().lines().collect();
        let topics = topics();
        assert_eq!(lines.len(), topics.len());
        for (line, topic) in lines.iter().zip(&topics) {
            assert_eq!(*line, format!("{}{GUIDE_TOPIC_SEPARATOR}{}", topic.name, topic.line));
            assert!(text(Some(topic.name)).unwrap().starts_with(topic.text));
        }
        assert!(text(Some(COMMAND_GUIDE_ALL)).unwrap().starts_with(GUIDE.trim_end()));
        assert!(text(Some("nothing")).unwrap_err().starts_with("'nothing' is not a topic of the guide: start, settings,"));
    }

    // every `electron guide <topic>` written in the docs, the code and the tests names a topic
    #[test]
    fn every_pointer_names_a_topic() {
        let names: Vec<&str> = topics().iter().map(|topic| topic.name).collect();
        let root = env!("CARGO_MANIFEST_DIR");
        let mut files: Vec<std::path::PathBuf> = ["GUIDE.md", "AGENTS.md", "README.md"].iter().map(|name| std::path::Path::new(root).join(name)).collect();
        let mut folders = vec![std::path::Path::new(root).join("src"), std::path::Path::new(root).join("tests")];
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
