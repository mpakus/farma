//! Bounded content search shared by regular files and archive member streams.
use crate::{encoding::Encoding, i18n};
use memchr::memmem::Finder;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const CHUNK: usize = 64 * 1024;
// A Unicode scalar in any of the available encodings fits in four bytes.
const NEIGHBOR: usize = 4;

pub(crate) struct Matcher {
    needle: Finder<'static>,
    encoding: Encoding,
    whole_word: bool,
    buffer: Vec<u8>,
}

impl Matcher {
    pub(crate) fn new(
        text: &str,
        encoding: Encoding,
        whole_word: bool,
        hex: bool,
    ) -> io::Result<Option<Self>> {
        if text.is_empty() {
            return Ok(None);
        }
        let (bytes, encoding) = if hex {
            (parse_hex(text)?, Encoding::Utf8)
        } else {
            (encoding.encode(text)?.into_owned(), encoding)
        };
        Ok(Some(Self {
            needle: Finder::new(&bytes).into_owned(),
            encoding,
            whole_word: whole_word && !hex,
            buffer: vec![0; CHUNK + bytes.len() - 1 + 2 * NEIGHBOR],
        }))
    }

    pub(crate) fn matches(
        &mut self,
        mut input: impl Read,
        cancel: &AtomicBool,
    ) -> io::Result<bool> {
        let mut base = 0_u64;
        let mut used = 0;
        let mut start = 0;
        let needle_len = self.needle.needle().len();
        let context = if self.whole_word { NEIGHBOR } else { 0 };

        loop {
            // At EOF, also test candidates with fewer than four bytes of lookahead.
            let eof = loop {
                if cancel.load(Relaxed) {
                    return Ok(false);
                }
                if used == self.buffer.len() {
                    break false;
                }
                match input.read(&mut self.buffer[used..]) {
                    Ok(0) => break true,
                    Ok(n) => used += n,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                    Err(err) => return Err(err),
                }
            };
            let bytes = &self.buffer[..used];
            let end = if eof { used } else { used - context };
            while start <= end
                && let Some(index) = self.needle.find(&bytes[start..end])
            {
                let pos = start + index;
                if (!self.encoding.utf16() || (base + pos as u64).is_multiple_of(2))
                    && (!self.whole_word
                        || word_boundaries(self.encoding, bytes, pos, pos + needle_len, base))
                {
                    return Ok(true);
                }
                // A rejected candidate may overlap the next one.
                start = pos + 1;
            }
            if eof {
                return Ok(false);
            }
            let next = end + 1 - needle_len;
            let discard = next - context;
            self.buffer.copy_within(discard..used, 0);
            used -= discard;
            base += discard as u64;
            start = context;
        }
    }
}

pub(crate) fn parse_hex(text: &str) -> io::Result<Vec<u8>> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            i18n::tr("Enter pairs of hexadecimal digits"),
        )
    };
    let mut bytes = Vec::new();
    let mut high = None;
    for c in text.chars() {
        if c.is_ascii_whitespace() && high.is_none() {
            continue;
        }
        let digit = u8::try_from(c.to_digit(16).ok_or_else(invalid)?).expect("hex digit");
        if let Some(first) = high.take() {
            bytes.push((first << 4) | digit);
        } else {
            high = Some(digit);
        }
    }
    if bytes.is_empty() || high.is_some() {
        return Err(invalid());
    }
    Ok(bytes)
}

fn word_boundaries(enc: Encoding, bytes: &[u8], start: usize, end: usize, base: u64) -> bool {
    let before = &bytes[start.saturating_sub(NEIGHBOR)..start];
    let after = &bytes[end..(end + NEIGHBOR).min(bytes.len())];
    let left = enc.display(before, 1);
    let previous = left.chars().next_back();
    // A leading Unicode BOM is a signature, not a preceding word character.
    (previous.is_none_or(separator)
        || (previous == Some('\u{feff}') && base + start as u64 == if enc.utf16() { 2 } else { 3 }))
        && enc.display(after, 1).chars().next().is_none_or(separator)
}

fn separator(c: char) -> bool {
    // Far's default System.WordDiv, plus whitespace and NUL as in FindFiles::IsWordDiv.
    c == '\0' || c.is_whitespace() || r#"~!%^&*()+|{}:"<>?`-=\[];',./"#.contains(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_match(enc: Encoding, whole: bool, hex: bool, query: &str, data: &[u8]) -> bool {
        Matcher::new(query, enc, whole, hex)
            .unwrap()
            .unwrap()
            .matches(data, &AtomicBool::new(false))
            .unwrap()
    }

    #[test]
    fn word_boundaries_in_each_encoding_and_at_eof() -> io::Result<()> {
        for enc in [
            Encoding::Utf8,
            Encoding::Utf16LeRaw,
            Encoding::Utf16BeRaw,
            Encoding::Windows1251,
            Encoding::Cp866,
        ] {
            for (text, yes) in [
                ("жук", true),
                ("!жук\0", true),
                ("ёжук", false),
                ("жуки", false),
                ("_жук", false),
                ("@жук", false),
                ("(жук)жук", true),
                ("ёжук жук", true),
            ] {
                assert_eq!(
                    test_match(enc, true, false, "жук", &enc.encode(text)?),
                    yes,
                    "{enc:?} {text}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn chunk_edges_do_not_create_word_boundaries() {
        for offset in CHUNK - 12..CHUNK + 14 {
            for pad in ["\u{3000}", "𐐀"] {
                for suffix in ["\u{3000}", "猫"] {
                    let data = format!("{}{pad}fox{suffix}", ".".repeat(offset));
                    let yes = pad == "\u{3000}" && suffix == "\u{3000}";
                    assert_eq!(
                        test_match(Encoding::Utf8, true, false, "fox", data.as_bytes()),
                        yes
                    );
                }
            }
        }
    }

    #[test]
    fn hex_is_raw_and_rejects_incomplete_or_invalid_pairs() {
        let enc = Encoding::Utf16BeRaw;
        assert!(test_match(enc, true, true, "00Ff 1a", &[4, 0, 255, 26, 3]));
        for bad in ["F", "00 A", "00GG", "0 F", "   ", "０１"] {
            assert!(Matcher::new(bad, enc, false, true).is_err());
        }
        assert!(Matcher::new("", enc, false, true).unwrap().is_none());
    }

    #[test]
    fn utf16_is_aligned_and_bom_allows_a_word_at_the_start() {
        assert!(!test_match(
            Encoding::Utf16LeRaw,
            false,
            false,
            "A",
            &[0, 65, 0]
        ));
        assert!(test_match(
            Encoding::Utf16LeRaw,
            true,
            false,
            "A",
            &[255, 254, 65, 0]
        ));
        assert!(test_match(
            Encoding::Utf8,
            true,
            false,
            "cat",
            b"\xef\xbb\xbfcat"
        ));
    }
}
