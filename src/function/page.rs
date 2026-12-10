// Static files at `/static/<path>`: Electron's three pages (repo `static/`, packed) and the project's `static/` (kinds in `STATIC_KIND`).
// Page = `/page/<name>`: `static/<name>.html` or `static/<name>/index.html` (a split page). Read once at start: changes need a restart.

use std::collections::HashMap;
use std::path::Path;

use crate::constant::{tuned, MB_BYTES, STATIC_DEPTH_MAX, STATIC_FILE_BYTES_MAX, STATIC_FILES_MAX, STATIC_FOLDER, PAGE_INDEX, STATIC_KIND};
use crate::router::response::Kept;

pub struct Pages {
    // Electron's and the project's
    pub page: HashMap<String, Kept>,
    // by path inside the folder, `/`-separated; pages included
    pub file: HashMap<String, Kept>,
    // Electron's first, then the project's by name
    pub name: Vec<String>,
}

// By extension; unknown kinds are not served.
fn kind(path: &str) -> Option<&'static str> {
    let (_, ending) = path.rsplit_once('.')?;
    STATIC_KIND.iter().find(|(known, _)| *known == ending).map(|(_, kind)| *kind)
}

// Dotfiles skipped (system leftovers); links refused, so only what is in the folder is sent.
fn files(folder: &Path, inside: &str, depth: usize, found: &mut Vec<(String, Vec<u8>)>, errors: &mut Vec<String>) {
    let shown = |name: &str| format!("{STATIC_FOLDER}/{inside}{name}");
    let mut entries: Vec<std::fs::DirEntry> = match std::fs::read_dir(folder) {
        Ok(entries) => entries.filter_map(Result::ok).collect(),
        Err(error) => return errors.push(format!("'{STATIC_FOLDER}/{inside}' cannot be read: {error}")),
    };
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let Ok(name) = entry.file_name().into_string() else {
            errors.push(format!("'{STATIC_FOLDER}/{inside}': a file name is not text"));
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && depth < STATIC_DEPTH_MAX => files(&entry.path(), &format!("{inside}{name}/"), depth + 1, found, errors),
            Ok(kind) if kind.is_dir() => errors.push(format!("'{}': folders go {STATIC_DEPTH_MAX} deep at most", shown(&name))),
            Ok(kind) if kind.is_file() => match std::fs::read(entry.path()) {
                Ok(body) if body.len() > STATIC_FILE_BYTES_MAX => errors.push(format!("'{}' is {} bytes: a file is {STATIC_FILE_BYTES_MAX} at most", shown(&name), body.len())),
                Ok(body) => found.push((format!("{inside}{name}"), body)),
                Err(error) => errors.push(format!("'{}' cannot be read: {error}", shown(&name))),
            },
            _ => errors.push(format!("'{}' is a link: only a file written in the folder is sent", shown(&name))),
        }
    }
}

// Part of its address.
fn name_is_valid(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '-' || letter == '_')
}

// `electron`: packed pages. No folder: no project static files.
pub fn read(folder: Option<&Path>, electron: Vec<(&'static str, Kept)>) -> Result<Pages, Vec<String>> {
    let mut name: Vec<String> = electron.iter().map(|(name, _)| (*name).to_string()).collect();
    // Electron's pages are also at /static/<name>.html
    let mut file: HashMap<String, Kept> = electron.iter().map(|(name, kept)| (format!("{name}.html"), kept.clone())).collect();
    let mut page: HashMap<String, Kept> = electron.into_iter().map(|(name, kept)| (name.to_string(), kept)).collect();
    let Some(folder) = folder.filter(|folder| folder.exists()) else {
        return Ok(Pages { page, file, name });
    };
    let (mut found, mut errors) = (Vec::new(), Vec::new());
    files(folder, "", 1, &mut found, &mut errors);
    if found.len() > STATIC_FILES_MAX {
        errors.push(format!("'{STATIC_FOLDER}' holds {} files: {STATIC_FILES_MAX} at most", found.len()));
    }
    let bytes: usize = found.iter().map(|(_, body)| body.len()).sum();
    let bytes_max = tuned().static_mb_max * MB_BYTES;
    if bytes > bytes_max {
        errors.push(format!("'{STATIC_FOLDER}' holds {bytes} bytes: {bytes_max} at most (they are kept in memory)"));
    }
    let mut own = Vec::new();
    for (path, body) in found {
        let Some(kind) = kind(&path) else {
            errors.push(format!("'{STATIC_FOLDER}/{path}': a file of this kind is not served (only {})", STATIC_KIND.iter().map(|(ending, _)| *ending).collect::<Vec<_>>().join(", ")));
            continue;
        };
        // page: an .html at the top, or a subfolder's index.html
        let named = match path.split('/').collect::<Vec<_>>()[..] {
            [single] => single.strip_suffix(".html"),
            [inside, PAGE_INDEX] => Some(inside),
            _ => None,
        };
        // made (and compressed) once, shared by both maps
        let kept = Kept::new(body, kind);
        if let Some(named) = named {
            if !name_is_valid(named) {
                errors.push(format!("'{STATIC_FOLDER}/{path}': a page's name is lowercase letters, digits, - and _ (it is in its address)"));
            } else if name.iter().any(|other| other == named) {
                errors.push(format!("'{STATIC_FOLDER}/{path}': page '{named}' is Electron's own, choose another name"));
            } else if own.iter().any(|other| other == named) {
                errors.push(format!("'{STATIC_FOLDER}/{path}': page '{named}' is written twice, as a file and as a folder"));
            } else {
                own.push(named.to_string());
                page.insert(named.to_string(), kept.clone());
            }
        }
        file.insert(path, kept);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    own.sort();
    name.extend(own);
    Ok(Pages { page, file, name })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, written: &[(&str, &str)]) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("electron_page_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for (path, text) in written {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        folder
    }

    fn electron() -> Vec<(&'static str, Kept)> {
        vec![("api", Kept::new("api", "text/html; charset=utf-8"))]
    }

    #[test]
    fn a_page_is_a_file_or_a_folder_with_an_index() {
        let folder = folder("good", &[("home.html", "<p>home</p>"), ("panel/index.html", "<p>panel</p>"), ("panel/js/app.js", "let a;"), ("panel/part.html", "<p>part</p>"), (".DS_Store", "x")]);
        let pages = read(Some(&folder), electron()).unwrap();
        assert_eq!(pages.name, ["api", "home", "panel"]);
        assert!(pages.page.contains_key("panel") && pages.page.contains_key("home") && !pages.page.contains_key("part"));
        // every file by path, pages too; dotfiles not
        let mut paths: Vec<&String> = pages.file.keys().collect();
        paths.sort();
        assert_eq!(paths, ["api.html", "home.html", "panel/index.html", "panel/js/app.js", "panel/part.html"]);
        assert_eq!(read(Some(&folder.join("nothing")), electron()).unwrap().name, ["api"]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn every_problem_of_the_folder_is_named() {
        let folder = folder("bad", &[("api.html", ""), ("Home.html", ""), ("task.html", ""), ("task/index.html", ""), ("task/run.exe", "")]);
        let errors = read(Some(&folder), electron()).err().unwrap().join("; ");
        for problem in ["'static/api.html': page 'api' is Electron's own", "'static/Home.html': a page's name is lowercase letters", "'static/task.html': page 'task' is written twice", "'static/task/run.exe': a file of this kind is not served"] {
            assert!(errors.contains(problem), "{problem} in {errors}");
        }
        let _ = std::fs::remove_dir_all(folder);
    }
}
