//! Search in the archive worker. Validate the full index and identity before publishing matches.
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use super::{
    Budget, MAX_ENTRIES, MAX_SCAN, Operation, Reply, Stamp, add_to_index, exchange, invalid,
    member_path, path_bytes, visit, with_archive, write_frame,
};
use crate::{masks::Masks, search_matcher::Matcher, search_worker::SearchOptions};

type MemberHits = Vec<(PathBuf, bool)>;

pub(crate) fn find_members(
    path: &Path,
    directory: &Path,
    mask: &Masks,
    content: &str,
    options: SearchOptions,
    cancel: &AtomicBool,
) -> io::Result<(Stamp, MemberHits)> {
    let mut stamp = None;
    let mut hits = Vec::new();
    exchange(
        &Operation::Search {
            archive: path_bytes(path),
            directory: path_bytes(directory),
            mask: mask.to_owned(),
            content: content.to_owned(),
            options,
        },
        cancel,
        |reply| match reply {
            Reply::Stamp(value) if stamp.is_none() => {
                stamp = Some(value);
                Ok(())
            }
            Reply::Entry { path, info } if hits.len() < MAX_ENTRIES => {
                hits.push((member_path(&path)?, info.directory));
                Ok(())
            }
            _ => Err(invalid("unexpected archive index response")),
        },
    )?;
    Ok((
        stamp.ok_or_else(|| invalid("archive worker omitted file identity"))?,
        hits,
    ))
}

pub(super) fn run(
    path: &Path,
    dir: &Path,
    mask: &Masks,
    content: &str,
    options: SearchOptions,
    output: &mut impl Write,
) -> io::Result<()> {
    let mut matcher = Matcher::new(content, options.encodings, options.whole_words, options.hex)?;
    let eligible = |path: &Path, info: super::MemberInfo| {
        path != dir
            && path.starts_with(dir)
            && (options.recursive || path.parent() == Some(dir))
            && path.file_name().is_some_and(|name| mask.matches(name))
            && (mask.bounds.is_none() || (!info.directory && mask.member_matches(info)))
    };
    let mut index = BTreeMap::new();
    let mut hits = BTreeSet::new();
    // Cap decoded bytes too: highly compressible ZIP entries can be much larger than their input.
    let allowance = std::cell::Cell::new(MAX_SCAN);
    // The parent terminates this process on cancellation or timeout.
    let stop = AtomicBool::new(false);
    with_archive(path, None, |archive, format, stamp| {
        write_frame(output, &Reply::Stamp(stamp))?;
        visit(archive, format, |path, info, data| {
            *add_to_index(&mut index, path, info.directory)? = info;
            if let Some(filter) = &mut matcher
                && !info.directory
                && eligible(path, info)
            {
                let bounded = Budget {
                    input: data,
                    allowance: &allowance,
                };
                if filter.matches(bounded, &stop)? {
                    hits.insert(path.to_owned());
                }
            }
            Ok(())
        })
    })?;
    if !dir.as_os_str().is_empty() && !index.get(dir).is_some_and(|info| info.directory) {
        return Err(invalid("Search root is no longer a directory"));
    }
    for (path, info) in index {
        let found = if matcher.is_some() {
            hits.contains(&path)
        } else {
            eligible(&path, info) && (!info.directory || (options.folders && !options.hex))
        };
        if found {
            write_frame(
                output,
                &Reply::Entry {
                    path: path_bytes(&path),
                    info,
                },
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::read_frame;
    use std::fs::File;
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    fn search_validates_members_and_includes_implicit_folders() -> io::Result<()> {
        let fixtures = tempfile::tempdir()?;
        let path = fixtures.path().join("tree.zip");
        let mut zip = ZipWriter::new(File::create(&path)?);
        for (name, content) in [
            ("deep/item.txt", "neЯdle"),
            ("deep/skip.txt", "other"),
            ("top.txt", "other"),
        ] {
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(content.as_bytes())?;
        }
        zip.finish()?;
        let run_query = |dir: &str,
                         mask: &str,
                         content: &str,
                         options: SearchOptions|
         -> io::Result<Vec<(String, bool)>> {
            let mut bytes = Vec::new();
            run(
                &path,
                Path::new(dir),
                &Masks::parse(mask.into())?,
                content,
                options,
                &mut bytes,
            )?;
            let mut replies = bytes.as_slice();
            assert!(matches!(
                read_frame::<Reply>(&mut replies)?,
                Reply::Stamp(_)
            ));
            let mut hits = Vec::new();
            while !replies.is_empty() {
                let Reply::Entry { path, info } = read_frame(&mut replies)? else {
                    panic!("expected member")
                };
                hits.push((String::from_utf8(path).unwrap(), info.directory));
            }
            Ok(hits)
        };
        let shallow = SearchOptions {
            folders: true,
            recursive: false,
            ..SearchOptions::default()
        };
        assert_eq!(
            run_query("", "*", "", shallow)?,
            [("deep".into(), true), ("top.txt".into(), false)]
        );
        assert_eq!(
            run_query(
                "deep",
                "*.txt",
                "d0 af",
                SearchOptions {
                    hex: true,
                    ..shallow
                }
            )?,
            [("deep/item.txt".into(), false)]
        );
        assert!(run_query("missing", "*", "", shallow).is_err());
        Ok(())
    }
}
