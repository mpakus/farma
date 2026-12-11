//! Read repository metadata only, with the same cancellation and output limits as media helpers.
use super::{Budget, PREVIEW_TIME, tools};
use crate::i18n;
use std::{io, path::Path, process::Command, sync::atomic::AtomicBool, time::Instant};

const PAGE: usize = 24;

#[derive(Clone)]
pub(crate) struct Target {
    pub label: String,
    pub oid: String,
}

#[derive(Clone, Default)]
pub(crate) enum Screen {
    #[default]
    History,
    Branches,
    Detail(String),
}

#[derive(Clone, Default)]
pub(crate) struct Query {
    pub target: Option<Target>,
    pub screen: Screen,
    pub search: String,
    pub page: usize,
}

pub(crate) struct Page {
    pub target: Target,
    pub rows: Vec<Target>,
    pub more: bool,
}

struct Repo<'a> {
    path: &'a Path,
    budget: Budget<'a>,
}

impl Repo<'_> {
    fn output(&self, args: &[&str], allow_one: bool) -> io::Result<Option<Vec<u8>>> {
        let mut cmd = Command::new("git");
        cmd.stdin(std::process::Stdio::null());
        // Keep discovery in the selected repository. Disable paging, optional writes,
        // network-backed lazy fetches and configured signature verification programs.
        for (key, _) in std::env::vars_os() {
            if key.as_encoded_bytes().starts_with(b"GIT_") {
                cmd.env_remove(key);
            }
        }
        cmd.env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_NO_LAZY_FETCH", "1")
            .args([
                "--no-pager",
                "--no-optional-locks",
                "--no-replace-objects",
                "-C",
            ])
            .arg(self.path)
            .args(["-c", "log.showSignature=false", "-c", "color.ui=false"])
            .args(args);
        let (status, output) = tools::command_output(&mut cmd, "git", 1024 * 1024, &self.budget)?;
        if status.success() {
            Ok(Some(output))
        } else if allow_one && status.code() == Some(1) {
            Ok(None)
        } else {
            Err(io::Error::other(i18n::format(
                "{0} failed ({1})",
                &[&"git", &status],
            )))
        }
    }

    fn run(&self, args: &[&str]) -> io::Result<Vec<u8>> {
        Ok(self.output(args, false)?.expect("successful git command"))
    }

    fn head(&self) -> io::Result<Target> {
        let branch = self.output(&["symbolic-ref", "--quiet", "--short", "HEAD"], true)?;
        let oid = self.output(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"], true)?;
        Ok(Target {
            label: branch.map_or_else(|| i18n::tr("Detached HEAD").to_owned(), |s| line(&s)),
            oid: oid.map_or_else(String::new, |s| line(&s)),
        })
    }

    fn history(&self, query: &Query, tip: &str) -> io::Result<Vec<Target>> {
        if tip.is_empty() {
            return Ok(Vec::new());
        }
        let mut revision = tip.to_owned();
        let search = &query.search;
        let hash =
            (7..=64).contains(&search.len()) && search.bytes().all(|b| b.is_ascii_hexdigit());
        if hash {
            let Some(found) = self.output(
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{search}^{{commit}}"),
                ],
                true,
            )?
            else {
                return Ok(Vec::new());
            };
            revision = line(&found);
            if !revision.starts_with(&search.to_ascii_lowercase())
                || self
                    .output(&["merge-base", "--is-ancestor", &revision, tip], true)?
                    .is_none()
            {
                return Ok(Vec::new());
            }
        }
        let limit = format!("--max-count={}", if hash { 1 } else { PAGE + 1 });
        let skip = format!("--skip={}", query.page.saturating_mul(PAGE));
        let pattern = format!("--grep={search}");
        let mut args = vec![
            "log",
            "-z",
            "--no-notes",
            "--no-decorate",
            "--format=%H%x00%s",
            &limit,
            &skip,
        ];
        if !hash && !search.is_empty() {
            args.extend(["--fixed-strings", "--regexp-ignore-case", &pattern]);
        }
        args.extend([&revision, "--"]);
        let bytes = self.run(&args)?;
        let fields: Vec<_> = bytes.split(|&c| c == 0).collect();
        Ok(fields
            .chunks_exact(2)
            .map(|pair| Target {
                oid: line(pair[0]),
                label: line(pair[1]),
            })
            .collect())
    }

    fn branches(&self, page: usize) -> io::Result<Vec<Target>> {
        let skip = page.saturating_mul(PAGE);
        let limit = format!("--count={}", skip.saturating_add(PAGE + 1));
        let data = self.run(&[
            "for-each-ref",
            "--sort=refname",
            "--format=%(objectname)%00%(refname)",
            &limit,
            "refs/heads",
            "refs/remotes",
        ])?;
        Ok(data
            .split(|&b| b == b'\n')
            .skip(skip)
            .filter_map(|row| {
                let split = row.iter().position(|&b| b == 0)?;
                let name = &row[split + 1..];
                Some(Target {
                    oid: line(&row[..split]),
                    label: line(
                        name.strip_prefix(b"refs/heads/")
                            .or_else(|| name.strip_prefix(b"refs/"))
                            .unwrap_or(name),
                    ),
                })
            })
            .collect())
    }
}

fn line(bytes: &[u8]) -> String {
    crate::status_line(String::from_utf8_lossy(bytes).trim_end())
}

pub(crate) fn read(path: &Path, query: &Query, cancel: &AtomicBool) -> io::Result<Option<Page>> {
    if !(path.join(".git").exists() || path.join("HEAD").is_file() && path.join("objects").is_dir())
    {
        return Ok(None);
    }
    let repo = Repo {
        path,
        budget: Budget {
            cancel,
            deadline: Instant::now() + PREVIEW_TIME,
        },
    };
    let target = match &query.target {
        Some(t) => t.clone(),
        None => repo.head()?,
    };
    let mut rows = match &query.screen {
        Screen::History => repo.history(query, &target.oid)?,
        Screen::Branches => repo.branches(query.page)?,
        Screen::Detail(oid) => {
            let bytes = repo.run(&[
                "show",
                "--no-patch",
                "--no-notes",
                "--no-decorate",
                "--format=%H%n%an <%ae>%n%aI%n%n%B",
                oid,
                "--",
            ])?;
            String::from_utf8_lossy(&bytes)
                .lines()
                .map(|s| Target {
                    oid: String::new(),
                    label: crate::status_line(s),
                })
                .collect()
        }
    };
    let more = !matches!(query.screen, Screen::Detail(_)) && rows.len() > PAGE;
    if more {
        rows.truncate(PAGE);
    }
    Ok(Some(Page { target, rows, more }))
}
