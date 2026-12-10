use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;

fn placeholders(message: &str) -> BTreeSet<usize> {
    message
        .split('{')
        .skip(1)
        .filter_map(|part| part.split_once('}')?.0.parse().ok())
        .collect()
}

fn main() {
    println!("cargo:rerun-if-changed=locales");
    let mut messages = BTreeMap::new();
    let mut files: Vec<_> = fs::read_dir("locales")
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    files.sort();
    for path in files {
        if path.extension().is_none_or(|ext| ext != "tsv") {
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        for (i, line) in source.lines().enumerate() {
            if line.is_empty() {
                continue;
            }
            let columns: Vec<_> = line.split('\t').map(|s| s.replace("\\n", "\n")).collect();
            let row = format!("{}:{}", path.display(), i + 1);
            assert!(
                columns.len() == 8 && columns.iter().all(|s| !s.trim().is_empty()),
                "{row}: expected English and seven translations"
            );
            let vars = placeholders(&columns[0]);
            for translated in &columns[1..] {
                assert_eq!(
                    vars,
                    placeholders(translated),
                    "{row}: translation placeholders differ"
                );
            }
            assert!(
                messages
                    .insert(columns[0].clone(), columns[1..].to_vec())
                    .is_none(),
                "{row}: duplicate English key {}",
                columns[0]
            );
        }
    }
    let mut rust = String::from("static MESSAGES: &[(&str, [&str; 7])] = &[\n");
    for (key, values) in messages {
        writeln!(rust, "({key:?}, {values:?}),").unwrap();
    }
    rust.push_str("];\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("messages.rs"),
        rust,
    )
    .unwrap();
}
