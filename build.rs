//! Compile trusted release resources, never skills from the user's working directory.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    paths
}

fn field<'a>(header: &'a str, key: &str, path: &Path) -> &'a str {
    let mut values = header
        .lines()
        .filter_map(|l| l.strip_prefix(key))
        .map(str::trim);
    let value = values.next().unwrap_or_default();
    assert!(
        !value.is_empty() && values.next().is_none(),
        "{}: expected one {key} field",
        path.display()
    );
    value
}

fn main() {
    let root = Path::new("resources/skills");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut catalog = String::new();
    let mut resources = Vec::new();
    for dir in entries(root) {
        if !dir.is_dir() || dir.file_name().unwrap() == "acf" {
            continue;
        }
        let path = dir.join("SKILL.md");
        if !path.exists() {
            continue;
        }
        assert!(!dir.is_symlink() && !path.is_symlink());
        let body = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        let header = body
            .strip_prefix("---\n")
            .and_then(|s| s.split_once("\n---\n"))
            .unwrap_or_else(|| panic!("{}: missing front matter", path.display()))
            .0;
        let name = field(header, "name:", &path);
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && dir.file_name().unwrap() == name,
            "{}: invalid or mismatched skill name",
            path.display()
        );
        let description = field(header, "description:", &path);
        assert!(
            !description.starts_with(['>', '|']),
            "{}: description must be one line",
            path.display()
        );
        let id = format!("skill/{name}");
        catalog.push_str(&format!("- `acf resource {id} --json` — {description}\n"));
        for folder in ["references", "templates"] {
            let sub = dir.join(folder);
            if !sub.exists() {
                continue;
            }
            assert!(!sub.is_symlink());
            for file in entries(&sub) {
                if file.extension().is_none_or(|ext| ext != "md") {
                    continue;
                }
                assert!(!file.is_symlink() && file.is_file());
                let filename = file.file_name().unwrap().to_str().unwrap();
                resources.push((
                    format!("{id}/{folder}/{filename}"),
                    fs::read_to_string(file).unwrap(),
                ));
            }
        }
        resources.push((id, body));
    }
    let core = fs::read_to_string(root.join("acf/SKILL.md")).unwrap();
    let marker = "<!-- acf:default-skills -->";
    assert_eq!(core.matches(marker).count(), 1);
    resources.insert(
        0,
        ("skill".to_owned(), core.replace(marker, catalog.trim_end())),
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("skills.rs");
    fs::write(out, format!("&{resources:?}")).unwrap();
}
