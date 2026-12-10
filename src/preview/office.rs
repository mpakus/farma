use crate::i18n;
use std::io::{self, Read, Seek, SeekFrom};

use quick_xml::NsReader;
use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::Event;
use quick_xml::name::{Namespace, ResolveResult};
use zip::ZipArchive;

use super::{Budget, MIB, Preview, TEXT_LIMIT, invalid, text_lines};

const XML_LIMIT: u64 = MIB;
const MAX_ZIP_DIRECTORY: u32 = 4 * 1024 * 1024;
const MAX_ENTRIES: u16 = 10_000;

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Docx,
    Odt,
}

impl Kind {
    pub(super) fn from_extension(extension: &str) -> Option<Self> {
        match extension {
            "docx" => Some(Self::Docx),
            "odt" => Some(Self::Odt),
            _ => None,
        }
    }

    fn namespace_matches(self, namespace: &ResolveResult<'_>) -> bool {
        let ResolveResult::Bound(Namespace(bytes)) = namespace else {
            return false;
        };
        match self {
            Self::Docx => matches!(
                *bytes,
                b"http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                    | b"http://purl.oclc.org/ooxml/wordprocessingml/main"
            ),
            Self::Odt => *bytes == b"urn:oasis:names:tc:opendocument:xmlns:text:1.0",
        }
    }
}

pub(super) fn preview(
    mut input: impl Read + Seek,
    kind: Kind,
    budget: &Budget<'_>,
) -> io::Result<Preview> {
    check_zip_directory(&mut input)?;
    let mut zip = ZipArchive::new(input).map_err(io::Error::other)?;
    let (heading, name) = match kind {
        Kind::Docx => (i18n::tr("DOCX preview"), "word/document.xml"),
        Kind::Odt => (i18n::tr("ODT preview"), "content.xml"),
    };
    let xml = zip.by_name(name).map_err(io::Error::other)?;
    if xml.size() > XML_LIMIT {
        return Err(invalid(i18n::tr(
            "office document XML exceeds the preview limit",
        )));
    }
    let mut bytes = Vec::new();
    xml.take(XML_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > XML_LIMIT {
        return Err(invalid(i18n::tr(
            "office document XML exceeds the preview limit",
        )));
    }
    let xml = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
    let text = extract_text(xml, kind, budget)?;
    let mut preview = Preview::new(heading);
    preview.lines = text_lines(&text);
    if preview.lines.is_empty() {
        preview
            .lines
            .push(i18n::tr("No readable paragraph text").into());
    }
    Ok(preview)
}

fn check_zip_directory(input: &mut (impl Read + Seek)) -> io::Result<()> {
    // Bound central-directory size before ZipArchive allocates its index.
    let length = input.seek(SeekFrom::End(0))?;
    let tail_len = length.min(65_557);
    input.seek(SeekFrom::Start(length - tail_len))?;
    let mut tail = vec![0; usize::try_from(tail_len).expect("ZIP tail is at most 64 KiB")];
    input.read_exact(&mut tail)?;
    let (record_offset, record) = (0..tail.len().saturating_sub(21))
        .rev()
        .find_map(|index| {
            let record = &tail[index..];
            if !record.starts_with(b"PK\x05\x06") {
                return None;
            }
            let comment = u16::from_le_bytes([record[20], record[21]]);
            (record.len() == 22 + usize::from(comment)).then_some((index, record))
        })
        .ok_or_else(|| invalid(i18n::tr("invalid office ZIP directory")))?;
    let count = u16::from_le_bytes([record[10], record[11]]);
    let size = u32::from_le_bytes([record[12], record[13], record[14], record[15]]);
    if count > MAX_ENTRIES || size > MAX_ZIP_DIRECTORY {
        return Err(invalid(i18n::tr(
            "office ZIP directory exceeds the preview limit",
        )));
    }
    let offset = u64::from(u32::from_le_bytes([
        record[16], record[17], record[18], record[19],
    ]));
    let end = offset + u64::from(size);
    if record[4..8] != [0; 4]
        || record[8..10] != record[10..12]
        || end != length - tail_len + record_offset as u64
    {
        return Err(invalid(i18n::tr("unsupported office ZIP directory layout")));
    }
    input.seek(SeekFrom::Start(offset))?;
    for _ in 0..count {
        let mut header = [0; 46];
        input.read_exact(&mut header)?;
        let variable: i64 = header[28..34]
            .chunks_exact(2)
            .map(|bytes| i64::from(u16::from_le_bytes([bytes[0], bytes[1]])))
            .sum();
        if !header.starts_with(b"PK\x01\x02") || input.seek(SeekFrom::Current(variable))? > end {
            return Err(invalid(i18n::tr("invalid office ZIP directory header")));
        }
    }
    if input.stream_position()? != end {
        return Err(invalid(i18n::tr(
            "unexpected records in the office ZIP directory",
        )));
    }
    input.rewind()
}

fn extract_text(xml: &str, kind: Kind, budget: &Budget<'_>) -> io::Result<String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut result = String::new();
    let mut paragraph = 0usize;
    let mut word_text = 0usize;
    loop {
        budget.check()?;
        let (namespace, event) = reader.read_resolved_event().map_err(io::Error::other)?;
        let matches_namespace = kind.namespace_matches(&namespace);
        let captures_text = paragraph > 0 && (matches!(kind, Kind::Odt) || word_text > 0);
        match event {
            Event::Start(tag) if matches_namespace => match (kind, tag.local_name().as_ref()) {
                (Kind::Docx | Kind::Odt, b"p") | (Kind::Odt, b"h") => paragraph += 1,
                (Kind::Docx, b"t") => word_text += 1,
                (_, b"tab") if paragraph > 0 => push_text(&mut result, "\t"),
                (Kind::Docx, b"br" | b"cr") | (Kind::Odt, b"line-break") if paragraph > 0 => {
                    push_text(&mut result, "\n");
                }
                (Kind::Odt, b"s") if paragraph > 0 => {
                    let count = tag
                        .attributes()
                        .flatten()
                        .find(|attribute| attribute.key.local_name().as_ref() == b"c")
                        .and_then(|attribute| {
                            std::str::from_utf8(&attribute.value)
                                .ok()?
                                .parse::<usize>()
                                .ok()
                        })
                        .unwrap_or(1)
                        .min(64);
                    push_text(&mut result, &" ".repeat(count));
                }
                _ => {}
            },
            Event::End(tag) if matches_namespace => match (kind, tag.local_name().as_ref()) {
                (Kind::Docx | Kind::Odt, b"p") | (Kind::Odt, b"h") => {
                    paragraph = paragraph.saturating_sub(1);
                    push_text(&mut result, "\n");
                }
                (Kind::Docx, b"t") => word_text = word_text.saturating_sub(1),
                _ => {}
            },
            Event::Text(text) if captures_text => {
                push_text(&mut result, &text.decode().map_err(io::Error::other)?);
            }
            Event::CData(text) if captures_text => {
                push_text(&mut result, &text.decode().map_err(io::Error::other)?);
            }
            Event::GeneralRef(reference) if captures_text => {
                if let Some(ch) = reference.resolve_char_ref().map_err(io::Error::other)? {
                    push_text(&mut result, ch.encode_utf8(&mut [0; 4]));
                } else if let Some(text) =
                    resolve_xml_entity(&reference.decode().map_err(io::Error::other)?)
                {
                    push_text(&mut result, text);
                }
            }
            Event::DocType(_) => {
                return Err(invalid(i18n::tr("document XML DTDs are unsupported")));
            }
            Event::Eof => break,
            _ => {}
        }
        if result.len() >= TEXT_LIMIT - 4 {
            push_text(&mut result, "…");
            break;
        }
    }
    Ok(result)
}

fn push_text(output: &mut String, text: &str) {
    let mut length = (TEXT_LIMIT - output.len()).min(text.len());
    while !text.is_char_boundary(length) {
        length -= 1;
    }
    output.push_str(&text[..length]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    #[test]
    fn extracts_paragraphs_from_a_docx_container() -> io::Result<()> {
        use std::io::Write as _;

        let stop = AtomicBool::new(false);
        let budget = Budget {
            cancel: &stop,
            deadline: Instant::now() + Duration::from_secs(1),
        };
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )?;
        writer.write_all(
            br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>First &amp; &#x2605;</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p></w:body></w:document>"#
        )?;
        let mut file = writer.finish()?;
        file.rewind()?;
        let preview = preview(file, Kind::Docx, &budget)?;
        assert_eq!(preview.lines, ["First & ★", "Second"]);
        Ok(())
    }

    #[test]
    fn refuses_entities_declared_by_an_office_document() {
        let stop = AtomicBool::new(false);
        let budget = Budget {
            cancel: &stop,
            deadline: Instant::now() + Duration::from_secs(1),
        };
        let error = extract_text(
            r#"<!DOCTYPE doc [<!ENTITY remote SYSTEM "https://example.invalid/">]><doc/>"#,
            Kind::Odt,
            &budget,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
