// Version written once in `Cargo.toml`, repeated where projects copy it; a release bumps all (`docs/internal/release.md`). Tests hold each place equal and refuse a version tag anywhere else: a new mention joins the list or is not made.

// the one source
const VERSION: &str = env!("CARGO_PKG_VERSION");

// with the text just before it
const VERSION_PLACES: [(&str, &str); 6] = [
    ("Cargo.lock", ELECTRON_IN_LOCK),
    ("example/Cargo.lock", ELECTRON_IN_LOCK),
    ("example/Cargo.toml", TAG_KEY),
    ("README.md", TAG_ARGUMENT),
    ("docs/guide/code.md", TAG_KEY),
    ("docs/guide/deploy.md", TAG_ARGUMENT),
];
const ELECTRON_IN_LOCK: &str = "name = \"electron\"\nversion = \"";
const TAG_KEY: &str = "tag = \"v";
const TAG_ARGUMENT: &str = "--tag v";

// history and dependency versions
const OTHER_VERSIONS_ALLOWED: [&str; 3] = ["CHANGELOG.md", "Cargo.lock", "example/Cargo.lock"];

// `## X.Y.Z (YYYY-MM-DD)` once released, this before
const CHANGELOG_UNRELEASED: &str = "## Unreleased";
const CHANGELOG_HEADING: &str = "## ";
const DATE_FORM: &str = "dddd-dd-dd";

fn root() -> &'static std::path::Path {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read(file: &str) -> String {
    std::fs::read_to_string(root().join(file)).unwrap_or_else(|error| panic!("{file}: {error}"))
}

// `vX.Y.Z`, and every `tag` key's value
fn tags(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices('v') {
        let numbers: Vec<&str> = text[at + 1..].split(|c: char| !c.is_ascii_digit() && c != '.').next().unwrap_or("").split('.').collect();
        if numbers.len() >= 3 && numbers[..3].iter().all(|number| !number.is_empty()) {
            found.push(format!("v{}", numbers[..3].join(".")));
        }
    }
    for (at, key) in text.match_indices("tag = \"") {
        found.push(text[at + key.len()..].split('"').next().unwrap_or("").to_string());
    }
    found
}

#[test]
fn every_place_holds_the_version() {
    for (file, before) in VERSION_PLACES {
        let text = read(file);
        let written: Vec<&str> = text.match_indices(before).map(|(at, _)| text[at + before.len()..].split(['"', ' ', '\n']).next().unwrap()).collect();
        assert!(!written.is_empty(), "{file} does not write the version after {before:?}");
        assert!(written.iter().all(|version| *version == VERSION), "{file} writes version {written:?}, Cargo.toml {VERSION}");
    }
}

// version tags only in `VERSION_PLACES` (the version itself), the history and lock files
#[test]
fn no_other_version_tag() {
    let listed = std::process::Command::new("git").args(["ls-files", "-z"]).current_dir(root()).output().unwrap();
    assert!(listed.status.success(), "git ls-files failed");
    let mut wrong = Vec::new();
    for file in String::from_utf8(listed.stdout).unwrap().split('\0').filter(|file| !file.is_empty()) {
        if OTHER_VERSIONS_ALLOWED.contains(&file) {
            continue;
        }
        // deleted but unstaged, or not text
        let Ok(text) = std::fs::read_to_string(root().join(file)) else { continue };
        let place = VERSION_PLACES.iter().any(|(name, _)| *name == file);
        for tag in tags(&text) {
            if !place || tag != format!("v{VERSION}") {
                wrong.push(format!("{file}: {tag}"));
            }
        }
    }
    assert!(wrong.is_empty(), "version tags outside VERSION_PLACES, or not v{VERSION} (Cargo.toml): {wrong:?}");
}

// top entry: this version dated, or `## Unreleased` above this version's entry
#[test]
fn changelog_top_is_this_version_or_unreleased() {
    let changelog = read("CHANGELOG.md");
    let headings: Vec<&str> = changelog.lines().filter(|line| line.starts_with(CHANGELOG_HEADING)).collect();
    let released = if headings.first() == Some(&CHANGELOG_UNRELEASED) { headings.get(1) } else { headings.first() };
    let heading = released.copied().unwrap_or("");
    let date = heading.strip_prefix(&format!("{CHANGELOG_HEADING}{VERSION} (")).and_then(|rest| rest.strip_suffix(')')).unwrap_or("");
    let dated = date.len() == DATE_FORM.len() && date.chars().zip(DATE_FORM.chars()).all(|(c, form)| if form == 'd' { c.is_ascii_digit() } else { c == form });
    assert!(dated, "CHANGELOG.md's top entry is {:?}: it must be '{CHANGELOG_UNRELEASED}' above '## {VERSION} (YYYY-MM-DD)', or that entry itself (Cargo.toml {VERSION})", headings.first());
}

// every released entry `## X.Y.Z (`, each version once, newest first
#[test]
fn changelog_versions_descend() {
    let changelog = read("CHANGELOG.md");
    let versions: Vec<Vec<u64>> = changelog
        .lines()
        .filter(|line| line.starts_with(CHANGELOG_HEADING) && *line != CHANGELOG_UNRELEASED)
        .map(|line| {
            let version = line[CHANGELOG_HEADING.len()..].split(" (").next().unwrap_or("");
            let numbers: Vec<u64> = version.split('.').filter_map(|number| number.parse().ok()).collect();
            assert!(numbers.len() == 3 && version.split('.').count() == 3, "CHANGELOG.md heading {line:?} is not '## X.Y.Z (YYYY-MM-DD)'");
            numbers
        })
        .collect();
    assert!(!versions.is_empty(), "CHANGELOG.md has no released entry");
    assert!(versions.windows(2).all(|pair| pair[0] > pair[1]), "CHANGELOG.md's versions are not each once, newest first: {versions:?}");
}

#[test]
fn tags_are_found() {
    // `V` so this file holds no tag itself
    let text = "a V1.2.3, b V10.0.1-x; tag = \"V4.5.6\"; V1.2 and 1.2.3 are not".replace('V', "v");
    assert_eq!(tags(&text), ["V1.2.3", "V10.0.1", "V4.5.6", "V4.5.6"].map(|tag| tag.replace('V', "v")));
}
