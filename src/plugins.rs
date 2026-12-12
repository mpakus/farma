//! Discover trusted, installed preview providers without launching them.
use crate::i18n;
use std::{
    env,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::json;

use crate::{
    editor_plugins::{
        HIGHLIGHT_STATUS, LSP_STATUS, Program, ServiceStatus,
        wire::{Format, Process},
    },
    panels::display_path,
    preview::Preview,
};

const MAX_PACKAGES: usize = 128;
const MANIFEST_LIMIT: u64 = 16 * 1024;
const PREFIX_LIMIT: usize = 64 * 1024;

#[derive(Clone)]
pub(crate) struct PluginInfo {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) role: String,
    pub(crate) formats: String,
    pub(crate) source: String,
    pub(crate) status: String,
}

struct Entry {
    info: PluginInfo,
    provider: Option<Provider>,
    last_status: ServiceStatus,
}

#[derive(Clone)]
struct Provider {
    directory: PathBuf,
    executable: PathBuf,
    args: Vec<String>,
    extensions: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    name: String,
    executable: PathBuf,
    protocol_major: u32,
    #[serde(default)]
    protocol_minor: u32,
    roles: Vec<String>,
    #[serde(default)]
    extensions: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Registry {
    entries: Vec<Entry>,
}

impl Registry {
    pub(crate) fn discover() -> Self {
        let mut registry = Self::default();
        if env::var_os("FARMA_HOME").is_some_and(|v| !v.is_empty() && !Path::new(&v).is_absolute())
        {
            registry.problem(
                i18n::tr("User plugins"),
                Path::new("FARMA_HOME"),
                i18n::tr("an absolute directory is required"),
            );
        } else if let (Some(config), _) = crate::settings::profile_paths()
            && let Some(parent) = config.parent()
        {
            registry.scan(&parent.join("plugins"), i18n::tr("User plugins"));
        }
        if let Ok(binary) = env::current_exe()
            && let Some(bin) = binary.parent()
            && bin.file_name() == Some(OsStr::new("bin"))
            && let Some(prefix) = bin.parent()
        {
            registry.scan(
                &prefix.join("share/farma/plugins"),
                i18n::tr("Installed plugins"),
            );
        }
        registry.builtin(crate::sftp::ID, "SFTP", crate::sftp::FLAG);
        registry.builtin(crate::docker::ID, "Docker", "--docker-provider");
        registry.builtin(crate::kubernetes::ID, "Kubernetes", "--kubernetes-provider");
        registry.builtin(
            crate::agent_runs::ID,
            i18n::tr("AI agent runs"),
            crate::agent_runs::FLAG,
        );
        registry.builtin(
            crate::processes::ID,
            i18n::tr("Processes"),
            crate::processes::FLAG,
        );
        // Host commands never send panel paths to a subprocess.
        for (id, name) in [
            (
                crate::panels::compare::recursive::ID,
                i18n::tr("Recursive comparison"),
            ),
            (crate::batch::ID, i18n::tr("Batch rename")),
            (crate::working_sets::ID, i18n::tr("Working sets")),
        ] {
            if !registry
                .entries
                .iter()
                .any(|e| e.info.id == id && e.provider.is_some())
            {
                registry.push(
                    PluginInfo {
                        id: id.into(),
                        name: name.into(),
                        role: "panel.list".into(),
                        formats: String::new(),
                        source: "Farma".into(),
                        status: i18n::tr("Ready").into(),
                    },
                    None,
                );
            }
        }
        registry.editor(
            "FARMA_HIGHLIGHTER",
            i18n::tr("External highlighter"),
            "editor.highlight",
            i18n::tr("UTF-8 text"),
            &HIGHLIGHT_STATUS,
        );
        registry.editor(
            "FARMA_LSP",
            i18n::tr("Language server"),
            "editor.complete",
            i18n::tr("Server-defined languages"),
            &LSP_STATUS,
        );
        registry.editor(
            "FARMA_EDITOR_ACTION",
            i18n::tr("Run extension on selection"),
            "editor.action",
            i18n::tr("UTF-8 text"),
            &crate::editor_plugins::ACTION_STATUS,
        );
        registry
    }

    fn builtin(&mut self, id: &str, name: &str, flag: &str) {
        if !self
            .entries
            .iter()
            .any(|e| e.info.id == id && e.provider.is_some())
            && let Ok(executable) = env::current_exe()
            && let Some(directory) = executable.parent()
        {
            self.push(
                PluginInfo {
                    id: id.into(),
                    name: name.into(),
                    role: "panel.list, panel.read".into(),
                    formats: String::new(),
                    source: display_path(&executable),
                    status: i18n::tr("Ready").into(),
                },
                Some(Provider {
                    directory: directory.to_owned(),
                    executable,
                    args: vec![flag.into()],
                    extensions: Vec::new(),
                }),
            );
        }
    }

    pub(crate) fn list(&self) -> Vec<PluginInfo> {
        self.entries
            .iter()
            .map(|entry| {
                let mut info = entry.info.clone();
                if let Some(status) = entry.last_status.lock().expect("plugin status").as_ref() {
                    info.status.clone_from(status);
                }
                info
            })
            .collect()
    }

    pub(crate) fn panel(&self, index: usize) -> Option<PanelProvider> {
        let entry = self.entries.get(index)?;
        entry
            .info
            .role
            .split(", ")
            .any(|role| role == "panel.list")
            .then_some(())?;
        Some(PanelProvider {
            working_directory: entry.provider.as_ref()?.directory.clone(),
            program: entry.provider.clone()?,
            name: entry.info.name.clone(),
            id: entry.info.id.clone(),
        })
    }

    pub(crate) fn search_provider(&self) -> Option<PanelProvider> {
        self.entries
            .iter()
            .enumerate()
            .find_map(|(i, e)| (e.info.id == SEARCH_ID).then(|| self.panel(i)).flatten())
    }

    fn push(&mut self, info: PluginInfo, provider: Option<Provider>) {
        self.entries.push(Entry {
            info,
            provider,
            last_status: Arc::default(),
        });
    }

    fn problem(&mut self, name: &str, path: &Path, error: &str) {
        self.push(
            PluginInfo {
                id: String::new(),
                name: name.to_owned(),
                role: String::new(),
                formats: String::new(),
                source: display_path(path),
                status: i18n::format("Unavailable · {0}", &[&error]),
            },
            None,
        );
    }

    fn editor(
        &mut self,
        key: &str,
        name: &str,
        role: &str,
        formats: &str,
        runtime: &ServiceStatus,
    ) {
        let (source, status, last_status) = match Program::configured(key) {
            Ok(None) => return,
            Ok(Some(program)) => {
                let (status, slot) = match check_executable(&program.executable) {
                    Ok(()) => (i18n::tr("Configured").into(), Arc::clone(runtime)),
                    Err(e) => (i18n::format("Unavailable · {0}", &[&e]), Arc::default()),
                };
                (display_path(&program.executable), status, slot)
            }
            Err(e) => (
                key.into(),
                i18n::format("Unavailable · {0}", &[&e]),
                Arc::default(),
            ),
        };
        self.entries.push(Entry {
            info: PluginInfo {
                id: key.into(),
                name: name.into(),
                role: role.into(),
                formats: formats.into(),
                source,
                status,
            },
            provider: None,
            last_status,
        });
    }

    fn scan(&mut self, root: &Path, label: &str) {
        let packages = match package_dirs(root) {
            Ok(packages) => packages,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(e) => {
                self.problem(label, root, &e.to_string());
                return;
            }
        };
        for dir in packages {
            let path = dir.join("plugin.toml");
            match load_package(&dir) {
                Ok((mut info, provider)) => {
                    if provider.is_some()
                        && self
                            .entries
                            .iter()
                            .any(|e| e.provider.is_some() && e.info.id == info.id)
                    {
                        info.status =
                            i18n::tr("Shadowed by a higher-priority plugin with the same ID")
                                .into();
                        self.push(info, None);
                    } else {
                        self.push(info, provider);
                    }
                }
                Err(e) => self.problem(
                    &display_path(dir.file_name().unwrap_or_default().as_ref()),
                    &path,
                    &e.to_string(),
                ),
            }
        }
    }

    pub(crate) fn preview(
        &self,
        file: &File,
        path: &Path,
        cancel: &AtomicBool,
    ) -> io::Result<Option<Preview>> {
        let Some(ext) = path.extension().and_then(OsStr::to_str) else {
            return Ok(None);
        };
        let Some((entry, provider)) = self.entries.iter().find_map(|entry| {
            let provider = entry.provider.as_ref()?;
            provider
                .extensions
                .iter()
                .any(|e| e.eq_ignore_ascii_case(ext))
                .then_some((entry, provider))
        }) else {
            return Ok(None);
        };
        let reply = provider.render(file, path, ext, cancel);
        if cancel.load(Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                i18n::tr("preview cancelled"),
            ));
        }
        let mut status = entry.last_status.lock().expect("plugin status");
        match reply {
            Ok(preview) => {
                *status = Some(i18n::tr("Last preview succeeded").into());
                Ok(Some(preview))
            }
            Err(e) => {
                *status = Some(i18n::format("Preview failed · {0}", &[&e]));
                Ok(None)
            }
        }
    }
}

fn package_dirs(root: &Path) -> io::Result<Vec<PathBuf>> {
    if !root.symlink_metadata()?.is_dir() {
        return Err(io::Error::other(i18n::tr(
            "plugin root must be a directory",
        )));
    }
    let root = root.canonicalize()?;
    let mut packages = Vec::new();
    for (index, item) in fs::read_dir(root)?.enumerate() {
        if index == MAX_PACKAGES {
            return Err(io::Error::other(i18n::tr(
                "plugin root exceeds 128 entries",
            )));
        }
        let item = item?;
        if item.file_type()?.is_dir() || item.file_type()?.is_symlink() {
            packages.push(item.path());
        }
    }
    packages.sort();
    Ok(packages)
}

pub(crate) fn clean_line(text: &str, limit: usize) -> bool {
    text.chars().count() <= limit && !text.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

fn read_manifest(path: &Path) -> io::Result<Manifest> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(i18n::tr(
            "manifest must be a regular file",
        )));
    }
    let mut bytes = Vec::new();
    file.take(MANIFEST_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err(io::Error::other(i18n::tr("manifest exceeds 16 KiB")));
    }
    toml::from_slice(&bytes).map_err(|error| {
        let reason: String = error.message().chars().take(160).collect();
        io::Error::other(i18n::format(
            "invalid plugin.toml · {0}",
            &[&display_path(Path::new(&reason))],
        ))
    })
}

fn extension_labels(extensions: &[String]) -> String {
    extensions
        .iter()
        .map(|ext| format!(".{ext}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn load_package(dir: &Path) -> io::Result<(PluginInfo, Option<Provider>)> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::Error::other(i18n::tr(
            "plugin package must be a directory, not a symlink",
        )));
    }
    let path = dir.join("plugin.toml");
    let manifest = read_manifest(&path)?;
    if manifest.id == crate::working_sets::ID
        || manifest.id == crate::sftp::ID
        || manifest.id.is_empty()
        || manifest.id.len() > 128
        || !manifest
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        || manifest.name.trim().is_empty()
        || !clean_line(&manifest.name, 96)
    {
        return Err(io::Error::other(i18n::tr(
            "invalid plugin ID or display name",
        )));
    }

    let panel = manifest.roles.iter().any(|r| r == "panel.list");
    if (!panel && manifest.extensions.is_empty())
        || (panel && !manifest.extensions.is_empty())
        || manifest.extensions.len() > 64
        || !manifest.extensions.iter().all(|ext| {
            !ext.is_empty()
                && ext.len() <= 24
                && ext
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    {
        return Err(io::Error::other(i18n::tr(
            "invalid extensions (use simple names without dots)",
        )));
    }
    if manifest.roles.len() > 8 || !manifest.roles.iter().all(|role| clean_line(role, 64)) {
        return Err(io::Error::other(i18n::tr("invalid role names")));
    }
    let mut info = PluginInfo {
        name: if manifest.id == SEARCH_ID && manifest.name == "Search results" {
            i18n::tr("Search results").into()
        } else {
            manifest.name
        },
        id: manifest.id,
        role: manifest.roles.join(", "),
        formats: extension_labels(&manifest.extensions),
        source: display_path(&path),
        status: i18n::tr("Ready").into(),
    };
    let provider = Provider {
        directory: dir.to_owned(),
        executable: dir.join(&manifest.executable),
        args: Vec::new(),
        extensions: manifest.extensions,
    };
    let validation = if manifest.protocol_major != 1 || manifest.protocol_minor != 0 {
        Err(io::Error::other(i18n::format(
            "unsupported protocol {0}.{1} (expected 1.0)",
            &[&manifest.protocol_major, &manifest.protocol_minor],
        )))
    } else if !(manifest.roles == ["preview.render"]
        || (panel
            && manifest.roles.iter().any(|r| r == "panel.read")
            && manifest
                .roles
                .iter()
                .all(|r| matches!(r.as_str(), "panel.list" | "panel.read" | "panel.write"))
            && manifest
                .roles
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                == manifest.roles.len()))
    {
        Err(io::Error::other(i18n::tr("Unsupported plugin roles.")))
    } else if manifest.executable.as_os_str().is_empty()
        || !manifest
            .executable
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        Err(io::Error::other(i18n::tr(
            "executable must be relative to its plugin package",
        )))
    } else {
        provider.program().map(drop)
    };
    match validation {
        Ok(()) => Ok((info, Some(provider))),
        Err(error) => {
            info.status = i18n::format("Unavailable · {0}", &[&error]);
            Ok((info, None))
        }
    }
}

fn check_executable(path: &Path) -> io::Result<()> {
    let meta = path.metadata()?;
    if meta.is_file() {
        Ok(rustix::fs::access(path, rustix::fs::Access::EXEC_OK)?)
    } else {
        Err(io::Error::other(i18n::tr(
            "entry point must be an executable file",
        )))
    }
}

impl Provider {
    fn program(&self) -> io::Result<Program> {
        let executable = self.executable.canonicalize()?;
        if self.directory.canonicalize()? != self.directory
            || !executable.starts_with(&self.directory)
        {
            return Err(io::Error::other(i18n::tr(
                "executable escapes its plugin package",
            )));
        }
        check_executable(&executable)?;
        Ok(Program {
            executable,
            args: self.args.clone(),
        })
    }

    fn render(
        &self,
        file: &File,
        path: &Path,
        extension: &str,
        cancel: &AtomicBool,
    ) -> io::Result<Preview> {
        #[derive(Deserialize)]
        struct TextPreview {
            heading: String,
            lines: Vec<String>,
        }
        let stopped = || cancel.load(Relaxed);
        let deadline = Instant::now() + Duration::from_secs(2);
        if stopped() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                i18n::tr("preview cancelled"),
            ));
        }
        let size = file.metadata()?.len();
        let mut data = vec![
            0;
            usize::try_from(size)
                .unwrap_or(usize::MAX)
                .min(PREFIX_LIMIT)
        ];
        file.read_exact_at(&mut data, 0)?;
        let mut process =
            Process::spawn_in(&self.program()?, Format::Plugin, Some(&self.directory))?;
        process.send(&json!({"method":"hello","major":1}), deadline, &stopped)?;
        if process.receive(deadline, &stopped)?["major"].as_u64() != Some(1) {
            return Err(io::Error::other(i18n::tr("incompatible plugin handshake")));
        }
        let request = json!({"method":"preview.render","id":"h1","params":{
            "language": i18n::Language::active().code(),
            "name": display_path(path.file_name().unwrap_or_default().as_ref()), "extension":extension.to_ascii_lowercase(),
            "size":size,"data":STANDARD.encode(&data),"truncated":size > PREFIX_LIMIT as u64}});
        process.send(&request, deadline, &stopped)?;
        let mut reply = process.receive(deadline, &stopped)?;
        if reply["id"] != "h1" {
            return Err(io::Error::other(i18n::tr("unexpected preview reply ID")));
        }
        if let Some(error) = reply.get("error") {
            let message = error["message"]
                .as_str()
                .filter(|s| clean_line(s, 256) && !s.is_empty())
                .unwrap_or(i18n::tr("plugin reported an error"));
            return Err(io::Error::other(message.to_owned()));
        }
        let result: TextPreview = serde_json::from_value(reply["result"].take())
            .map_err(|_| io::Error::other(i18n::tr("invalid preview result")))?;
        if result.heading.trim().is_empty()
            || !clean_line(&result.heading, 128)
            || result.lines.len() > 160
            || result.lines.iter().map(String::len).sum::<usize>() > 32 * 1024
            || !result.lines.iter().all(|line| clean_line(line, 512))
        {
            return Err(io::Error::other(i18n::tr(
                "invalid or oversized preview text",
            )));
        }
        Ok(Preview::text(result.heading, result.lines))
    }
}

#[path = "panel_provider.rs"]
mod panel_provider;
pub(crate) use panel_provider::{
    PanelItem, PanelProvider, SEARCH_ID, provider_loop, search_order, search_provider_worker,
};

#[cfg(test)]
mod tests;
