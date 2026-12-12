mod install;

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use semver::Version;
use serde::Deserialize;

use crate::{App, Dialog, i18n, settings};
use install::{Channel, target};

const DAY: u64 = 86400;
const CURRENT: &str = env!("CARGO_PKG_VERSION");

fn error(label: &'static str) -> io::Error {
    io::Error::other(i18n::tr(label))
}

fn cancelled(flag: &AtomicBool) -> io::Result<()> {
    if flag.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            i18n::tr("Update cancelled."),
        ));
    }
    Ok(())
}

fn download(url: &str, file: &Path, limit: u64, cancel: &AtomicBool) -> io::Result<()> {
    cancelled(cancel)?;
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "8",
            "--max-time",
            "90",
            "--max-filesize",
            &limit.to_string(),
            "--output",
        ])
        .arg(file)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    loop {
        if cancel.load(Ordering::Relaxed) || fs::metadata(file).is_ok_and(|m| m.len() > limit) {
            let _ = child.kill();
            let _ = child.wait();
            cancelled(cancel)?;
            return Err(error("Update download failed."));
        }
        if let Some(status) = child.try_wait()? {
            if status.success() && fs::metadata(file)?.len() <= limit {
                return Ok(());
            }
            return Err(error("Update download failed."));
        }
        thread::sleep(Duration::from_millis(40));
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    size: u64,
}

pub(crate) struct Offer {
    version: String,
    notes: String,
    digest: String,
    size: u64,
}

impl Release {
    fn newer(self) -> io::Result<Option<Offer>> {
        let invalid = || error("Invalid release metadata.");
        if self.draft || self.prerelease {
            return Ok(None);
        }
        let tag = self.tag_name.strip_prefix('v').ok_or_else(invalid)?;
        let version = Version::parse(tag).map_err(|_| invalid())?;
        if !version.pre.is_empty()
            || !version.build.is_empty()
            || version <= Version::parse(CURRENT).expect("package version")
        {
            return Ok(None);
        }
        let file = format!("farma-{version}-{}.tar.gz", target());
        let asset = self
            .assets
            .into_iter()
            .find(|asset| asset.name == file)
            .ok_or_else(invalid)?;
        let digest = asset
            .digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .ok_or_else(invalid)?;
        if digest.len() != 64
            || !digest.bytes().all(|c| c.is_ascii_hexdigit())
            || !(1..=64 * 1024 * 1024).contains(&asset.size)
        {
            return Err(invalid());
        }
        let notes: String = self
            .body
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .take(400)
            .collect();
        Ok(Some(Offer {
            version: tag.to_owned(),
            notes,
            digest: digest.to_ascii_lowercase(),
            size: asset.size,
        }))
    }
}

impl Offer {
    pub(crate) fn description(&self) -> String {
        i18n::format(
            "Installed: {0}   Available: {1}\n{2}\n{3}",
            &[
                &CURRENT,
                &self.version,
                &self.notes,
                &format!(
                    "https://github.com/mpakus/farma/releases/tag/v{}",
                    self.version
                ),
            ],
        )
    }
}

enum Work {
    Checked(bool, Option<Offer>),
    Installed,
}
struct Job {
    thread: JoinHandle<io::Result<Work>>,
    cancel: Arc<AtomicBool>,
    installing: bool,
    manual: bool,
}

pub(crate) struct Updates {
    pub(crate) enabled: bool,
    next: u64,
    job: Option<Job>,
    pending: Option<(bool, Offer)>,
    installed: bool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Updates {
    pub(crate) fn new() -> Self {
        let enabled = settings::preference("automatic-updates").as_deref() == Some("on");
        let last = settings::preference("last-update-check")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            .min(now());
        Self {
            enabled,
            next: last.saturating_add(DAY),
            job: None,
            pending: None,
            installed: false,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub(crate) fn cancel_install(&self) -> bool {
        if let Some(job) = &self.job
            && job.installing
        {
            job.cancel.store(true, Ordering::Relaxed);
            return true;
        }
        false
    }

    fn start(
        &mut self,
        manual: bool,
        installing: bool,
        work: impl FnOnce(&AtomicBool) -> io::Result<Work> + Send + 'static,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        self.job = Some(Job {
            thread: thread::spawn(move || work(&flag)),
            cancel,
            installing,
            manual,
        });
    }

    fn check(&mut self, manual: bool) {
        self.next = now() + DAY;
        self.start(manual, false, move |cancel| {
            if !manual {
                settings::save_preference("last-update-check", &now().to_string())?;
            }
            let file = tempfile::NamedTempFile::new()?;
            download(
                "https://api.github.com/repos/mpakus/farma/releases/latest",
                file.path(),
                512 * 1024,
                cancel,
            )?;
            let release: Release = serde_json::from_reader(fs::File::open(file.path())?)?;
            Ok(Work::Checked(manual, release.newer()?))
        });
    }
}

impl Drop for Updates {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel.store(true, Ordering::Relaxed);
            let _ = job.thread.join();
        }
    }
}

impl App {
    pub(crate) fn check_updates(&mut self) {
        if self.updates.installed {
            self.status = i18n::tr("Update installed. Restart Farma to use it.").into();
        } else if self.updates.busy() {
            self.status = i18n::tr("An update operation is in progress.").into();
        } else {
            self.updates.check(true);
            self.status = i18n::tr("Checking for updates…").into();
        }
    }

    pub(crate) fn toggle_updates(&mut self) {
        let enabled = !self.updates.enabled;
        match settings::save_preference("automatic-updates", if enabled { "on" } else { "off" }) {
            Ok(()) => {
                self.updates.enabled = enabled;
                if !enabled {
                    self.updates.pending = None;
                    if let Some(job) = &self.updates.job
                        && !job.manual
                    {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                }
                self.status = i18n::tr(if enabled {
                    "Automatic checks enabled."
                } else {
                    "Automatic checks disabled."
                })
                .into();
            }
            Err(e) => self.navigation_result(Err(e)),
        }
    }

    pub(crate) fn poll_updates(&mut self) {
        if self
            .updates
            .job
            .as_ref()
            .is_some_and(|j| j.thread.is_finished())
        {
            let job = self.updates.job.take().expect("finished worker");
            match job
                .thread
                .join()
                .unwrap_or_else(|_| Err(error("Update worker failed.")))
            {
                Ok(Work::Checked(manual, Some(offer))) => {
                    if manual
                        || (self.updates.enabled
                            && settings::preference("skip-update").as_deref()
                                != Some(&offer.version))
                    {
                        self.updates.pending = Some((manual, offer));
                    }
                }
                Ok(Work::Checked(true, None)) => {
                    self.status = i18n::tr("Farma is up to date.").into();
                }
                Ok(Work::Installed) => {
                    self.updates.installed = true;
                    self.status = i18n::tr("Update installed. Restart Farma to use it.").into();
                }
                Err(e) if job.manual => self.navigation_result(Err(e)),
                _ => {}
            }
        }
        if let Some((manual, _)) = self.updates.pending.as_ref()
            && self.can_prompt_update(*manual)
        {
            let (_, offer) = self.updates.pending.take().expect("pending offer");
            self.dialog_state = crate::dialog_ui::State::default();
            self.dialog = Some(Dialog::Update(offer));
            self.status.clear();
        }
        if self.updates.enabled
            && !self.updates.installed
            && now() >= self.updates.next
            && !self.updates.busy()
            && self.updates.pending.is_none()
            && !matches!(self.dialog, Some(Dialog::Update(_)))
        {
            self.updates.enabled =
                settings::preference("automatic-updates").as_deref() == Some("on");
            if self.updates.enabled {
                self.updates.check(false);
            }
        }
    }

    fn can_prompt_update(&self, manual: bool) -> bool {
        self.menu.is_none()
            && self.dialog.is_none()
            && self.help.is_none()
            && self.plugins.is_none()
            && self.recording.is_none()
            && self.batch.is_none()
            && self.folder_menu.is_none()
            && self.opening.is_none()
            && self.source_picker.is_none()
            && self.editor.is_none()
            && self.viewer.is_none()
            && self.fast_find.is_none()
            && !self.find_visible()
            && (manual || (!self.console.editing() && !self.console.visible))
            && !self.console.running()
            && self.job.is_none()
            && self.comparing.is_none()
            && !self.quick_view.git_focused()
    }

    pub(crate) fn defer_update(&mut self) {
        self.updates.next = now() + DAY;
        if self.updates.enabled {
            self.navigation_result(settings::save_preference(
                "last-update-check",
                &now().to_string(),
            ));
        }
    }

    pub(crate) fn accept_update(&mut self, offer: Offer) {
        self.status = i18n::tr("Installing update…").into();
        self.updates.start(true, true, move |cancel| {
            Channel::detect()?.install(&offer, cancel)?;
            Ok(Work::Installed)
        });
    }

    pub(crate) fn skip_update(&mut self, offer: &Offer) {
        self.navigation_result(settings::save_preference("skip-update", &offer.version));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            body: None,
            prerelease: false,
            draft: false,
            assets: vec![Asset {
                name: format!("farma-{}-{}.tar.gz", &tag[1..], target()),
                size: 1024,
                digest: Some(format!("sha256:{}", "ad".repeat(32))),
            }],
        }
    }

    #[test]
    fn only_offers_newer_stable_releases_for_this_target() {
        for tag in [
            format!("v{CURRENT}"),
            "v0.0.1".into(),
            "v99.0.0-rc.1".into(),
        ] {
            assert!(release(&tag).newer().unwrap().is_none());
        }
        let mut draft = release("v99.0.0");
        draft.draft = true;
        assert!(draft.newer().unwrap().is_none());
        assert!(release("v99.0.0").newer().unwrap().is_some());
        let mut wrong = release("v99.0.0");
        wrong.assets[0].name = "another-target.tar.gz".into();
        assert!(wrong.newer().is_err());
        let mut missing = release("v99.0.0");
        missing.assets[0].digest = None;
        assert!(missing.newer().is_err());
    }
}
