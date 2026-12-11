use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

const MANIFEST: &str = include_str!("../../examples/plugins/delimited/plugin.toml");
const EXAMPLE: &str = include_str!("../../examples/plugins/delimited/preview.py");

fn install(root: &Path, manifest: &str, program: &str) -> io::Result<PathBuf> {
    let directory = root.join("delimited");
    fs::create_dir_all(&directory)?;
    fs::write(directory.join("plugin.toml"), manifest)?;
    let executable = directory.join("preview.py");
    fs::write(&executable, program)?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))?;
    Ok(directory)
}

#[test]
fn independent_install_previews_csv_without_consuming_the_fallback_input() -> io::Result<()> {
    use std::io::Seek;
    let tmp = tempfile::tempdir()?;
    let user = tmp.path().join("user");
    let packaged = tmp.path().join("installed");
    install(&user, MANIFEST, EXAMPLE)?;
    install(&packaged, MANIFEST, EXAMPLE)?;
    let mut registry = Registry::default();
    registry.scan(&user, "User");
    registry.scan(&packaged, "Installed");
    let rows = registry.list();
    assert_eq!(rows[0].id, "org.farma.delimited");
    assert_eq!(rows[0].formats, ".csv, .tsv");
    assert!(rows[1].status.contains("Shadowed"));
    let sample = tmp.path().join("2026.CSV");
    fs::write(&sample, "title,author\n\"first, second\",Renat\n")?;
    let mut file = File::open(&sample)?;
    let preview = registry
        .preview(&file, &sample, &AtomicBool::new(false))?
        .unwrap();
    assert_eq!(preview.heading, "Table preview");
    assert_eq!(
        preview.lines,
        [
            "2 columns · 1 data row",
            "title │ author",
            "first, second │ Renat"
        ]
    );
    assert_eq!(file.stream_position()?, 0);
    assert!(registry.list()[0].status.contains("succeeded"));
    Ok(())
}

#[test]
fn invalid_packages_are_visible_and_cannot_replace_a_working_provider() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let user = tmp.path().join("user");
    let installed = tmp.path().join("installed");
    install(
        &user,
        &MANIFEST.replace("protocol_major = 1", "protocol_major = 9"),
        EXAMPLE,
    )?;
    install(&installed, MANIFEST, EXAMPLE)?;
    symlink(installed.join("delimited"), user.join("link"))?;
    let mut registry = Registry::default();
    registry.scan(&user, "User");
    registry.scan(&installed, "Installed");
    let rows = registry.list();
    assert_eq!(rows[0].name, "Delimited table");
    assert!(rows[0].status.contains("unsupported protocol 9"));
    assert!(rows[1].status.contains("symlink"));
    assert_eq!(rows[2].status, "Ready");
    Ok(())
}

#[test]
fn checked_responses_and_confined_entry_points_fall_back_safely() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("plugins");
    let dir = install(
        &root,
        MANIFEST,
        &EXAMPLE.replace(
            "result = preview(request[\"params\"])",
            "result = {'heading':'bad','lines':['\\x1b[2J']}",
        ),
    )?;
    let item = tmp.path().join("unicode.csv");
    fs::write(&item, b"hello")?;
    let file = File::open(&item)?;
    let cancel = AtomicBool::new(false);
    let mut registry = Registry::default();
    registry.scan(&root, "User");
    assert!(registry.preview(&file, &item, &cancel)?.is_none());
    assert!(
        registry.list()[0]
            .status
            .contains("invalid or oversized preview text")
    );
    fs::remove_file(dir.join("preview.py"))?;
    symlink("/bin/sh", dir.join("preview.py"))?;
    assert!(registry.preview(&file, &item, &cancel)?.is_none());
    assert!(registry.list()[0].status.contains("escapes"));
    Ok(())
}

#[test]
fn discovery_never_runs_the_program_and_a_slow_provider_times_out() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("plugins");
    let script = "#!/bin/sh\ntouch \"${0%/*}/started\"\nexec /bin/sleep 30\n";
    let package = install(&root, MANIFEST, script)?;
    let marker = package.join("started");
    let mut registry = Registry::default();
    registry.scan(&root, "User");
    assert!(!marker.exists());
    let item = tmp.path().join("a.csv");
    fs::write(&item, b"text")?;
    let file = File::open(&item)?;
    assert!(
        registry
            .preview(&file, &item, &AtomicBool::new(true))
            .is_err()
    );
    assert!(!marker.exists());
    assert_eq!(registry.list()[0].status, "Ready");
    assert!(
        registry
            .preview(&file, &item, &AtomicBool::new(false))?
            .is_none()
    );
    assert!(marker.exists());
    assert!(
        registry.list()[0]
            .status
            .contains("did not respond in time")
    );
    Ok(())
}

#[test]
fn panel_provider_rejects_duplicate_ids_and_invalid_bytes() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("root");
    let manifest = MANIFEST
        .replace(
            "preview.render",
            "panel.list\", \"panel.read\", \"panel.write",
        )
        .replace("extensions = [\"csv\", \"tsv\"]", "");
    let script = r#"#!/usr/bin/env python3
import json, struct, sys
def frame():
    length, = struct.unpack(">I", sys.stdin.buffer.read(4))
    return json.loads(sys.stdin.buffer.read(length))
def send(value):
    body = json.dumps(value).encode()
    sys.stdout.buffer.write(struct.pack(">I", len(body)) + body)
    sys.stdout.buffer.flush()
frame()
send({"major": 1})
call = frame()
entry = {"name": "same", "id": "same", "directory": False}
result = {"entries": [entry, entry], "more": False} if call["method"] == "panel.list" else {"data": "!?", "eof": True}
send({"id": call["id"], "result": result})
"#;
    install(&root, &manifest, script)?;
    let mut registry = Registry::default();
    registry.scan(&root, "User");
    assert!(registry.list()[0].role.contains("panel.write"));
    let provider = registry.panel(0).expect("valid independent provider");
    let cancel = AtomicBool::new(false);
    assert!(provider.list("", &cancel).is_err());
    assert!(provider.read("same", &cancel).is_err());
    Ok(())
}
