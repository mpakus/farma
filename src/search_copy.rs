//! Resolve search-hit locations before the ordinary copy worker publishes their leaf names.
use super::{Job, Worker, start, start_job, start_move, start_prepared};
use crate::{Operation, archive::Archive, i18n::tr, search_worker::SearchHit};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) enum LocalSources {
    Paths(Vec<PathBuf>),
    Results(Vec<SearchHit>),
}

impl From<Vec<PathBuf>> for LocalSources {
    fn from(paths: Vec<PathBuf>) -> Self {
        Self::Paths(paths)
    }
}

impl LocalSources {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Paths(paths) => paths.len(),
            Self::Results(hits) => hits.len(),
        }
    }

    pub(super) fn paths(&self) -> io::Result<Cow<'_, [PathBuf]>> {
        match self {
            Self::Paths(paths) => Ok(Cow::Borrowed(paths)),
            Self::Results(hits) => {
                let entries = hits
                    .iter()
                    .map(|hit| (hit.location.parts().0, hit))
                    .collect();
                Ok(Cow::Owned(
                    selected_roots(&entries, &mut HashSet::new())?
                        .into_iter()
                        .map(|(p, _)| p.to_owned())
                        .collect(),
                ))
            }
        }
    }

    pub(super) fn copy_to(
        &self,
        worker: &mut Worker,
        sources: &[PathBuf],
        root: &Path,
        metadata: &std::fs::Metadata,
    ) -> io::Result<()> {
        if let Self::Results(hits) = self {
            let by_path = hits
                .iter()
                .map(|h| (h.location.parts().0, h))
                .collect::<BTreeMap<_, _>>();
            for path in sources {
                worker.check_cancel()?;
                by_path[path.as_path()].check_local()?;
                worker.copy_into(std::slice::from_ref(path), root, metadata)?;
            }
            Ok(())
        } else {
            worker.copy_into(sources, root, metadata)
        }
    }
}

pub(crate) enum TransferSources {
    Sftp(crate::sftp::Workspace, Vec<crate::plugins::PanelItem>),
    Panel {
        archive: Option<Arc<Archive>>,
        paths: Vec<PathBuf>,
    },
    Results(Vec<SearchHit>),
}

impl TransferSources {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Panel { paths, .. } => paths.len(),
            Self::Sftp(_, files) => files.len(),
            Self::Results(hits) => hits.len(),
        }
    }

    pub(crate) fn start(self, operation: Operation, destination: PathBuf) -> io::Result<Job> {
        match self {
            Self::Sftp(workspace, files) => start_job("farma-sftp-download", move |worker| {
                let root = destination.canonicalize()?;
                let parent = root.metadata()?;
                if !parent.is_dir() {
                    return Err(io::Error::other(tr("Enter a destination directory.")));
                }
                for file in files {
                    worker.check_cancel()?;
                    worker
                        .download(&workspace, &file, &root, &parent)
                        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", file.name)))?;
                }
                Ok(())
            }),
            Self::Panel {
                archive: Some(archive),
                paths,
            } => start_prepared(destination, move |cancel| archive.stage(&paths, cancel)),
            Self::Panel { paths, .. } if matches!(operation, Operation::Move) => {
                start_move(paths, destination)
            }
            Self::Panel { paths, .. } => start(paths, destination),
            Self::Results(hits) => start_job("farma-search-copy", move |worker| {
                copy_results(worker, &hits, &destination)
            }),
        }
    }
}

fn selected_roots<'a>(
    entries: &BTreeMap<&'a Path, &'a SearchHit>,
    names: &mut HashSet<&'a OsStr>,
) -> io::Result<Vec<(&'a Path, &'a SearchHit)>> {
    let mut paths = Vec::new();
    for (&path, &hit) in entries {
        if path
            .ancestors()
            .skip(1)
            .any(|p| entries.get(p).is_some_and(|h| h.directory))
        {
            continue;
        }
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other(tr("missing file name")))?;
        if !names.insert(name) {
            return Err(io::Error::other(tr(
                "Selected results have the same destination name.",
            )));
        }
        hit.check_local()?;
        paths.push((path, hit));
    }
    Ok(paths)
}

fn copy_results(worker: &mut Worker, hits: &[SearchHit], destination: &Path) -> io::Result<()> {
    let root = destination.canonicalize()?;
    let parent = root.metadata()?;
    if !parent.is_dir() {
        return Err(io::Error::other(tr("Enter a destination directory.")));
    }
    // A directory covers its selected descendants only within the same source filesystem or archive.
    let mut groups = BTreeMap::<Option<&Path>, BTreeMap<&Path, &SearchHit>>::new();
    for hit in hits {
        worker.check_cancel()?;
        let (outer, member) = hit.location.parts();
        groups
            .entry(member.map(|_| outer))
            .or_default()
            .insert(member.unwrap_or(outer), hit);
    }
    let mut names = HashSet::new();
    let mut batches = Vec::new();
    for (archive, entries) in groups {
        let paths = selected_roots(&entries, &mut names)?;
        batches.push((archive, paths));
    }
    let check_source = |source: &Path| -> io::Result<()> {
        if source
            .strip_prefix(&root)
            .ok()
            .and_then(|p| p.iter().next())
            .is_some_and(|n| names.contains(n))
        {
            return Err(io::Error::other(tr(
                "A copy target contains a selected source.",
            )));
        }
        Ok(())
    };
    for (archive, entries) in &batches {
        worker.check_cancel()?;
        if let Some(path) = archive {
            check_source(&path.canonicalize()?)?;
            let current = crate::archive::Stamp::at(path)?;
            for (_, hit) in entries {
                if let Some(stamp) = hit.archive_stamp {
                    current.check(stamp)?;
                }
            }
        } else {
            let files = entries
                .iter()
                .map(|(p, _)| p.to_path_buf())
                .collect::<Vec<_>>();
            worker.destination_roots(&files, std::slice::from_ref(&root))?;
            for file in &files {
                check_source(file)?;
            }
        }
    }
    for (archive, entries) in batches {
        worker.check_cancel()?;
        if let Some(path) = archive {
            let archive = Archive::open(path.to_owned(), &worker.cancel)?;
            for (_, hit) in &entries {
                if let Some(stamp) = hit.archive_stamp {
                    archive.check_stamp(stamp)?;
                }
            }
            let members = entries
                .into_iter()
                .map(|(p, _)| p.to_owned())
                .collect::<Vec<_>>();
            let (sources, _scratch) = archive.stage(&members, &worker.cancel)?;
            worker.copy_into(&sources, &root, &parent)?;
        } else {
            for (source, hit) in entries {
                hit.check_local()?;
                worker.copy_into(&[source.to_owned()], &root, &parent)?;
            }
        }
    }
    Ok(())
}
