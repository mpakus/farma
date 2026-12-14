use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Masks {
    pub(crate) source: String,
    pub(crate) bounds: Option<crate::filters::Bounds>,
    include: Vec<String>,
    exclude: Vec<String>,
}

impl Masks {
    pub(crate) fn parse(source: String) -> io::Result<Self> {
        let mut include = Vec::new();
        let mut exclude = Vec::new();
        let mut excluding = false;
        let mut quoted = false;
        let mut start = 0;
        for (end, ch) in source
            .char_indices()
            .chain(std::iter::once((source.len(), ',')))
        {
            match ch {
                '"' => quoted = !quoted,
                ',' | ';' | '|' if !quoted => {
                    let pattern = source[start..end].trim().replace('"', "");
                    if !pattern.is_empty() {
                        let list = if excluding {
                            &mut exclude
                        } else {
                            &mut include
                        };
                        list.push(if pattern == "*.*" {
                            "*".into()
                        } else {
                            pattern
                        });
                    }
                    if ch == '|' {
                        if excluding {
                            return Err(io::Error::other(crate::i18n::tr(
                                "Use only one | in a mask list.",
                            )));
                        }
                        excluding = true;
                    }
                    start = end + 1;
                }
                _ => {}
            }
        }
        if quoted {
            return Err(io::Error::other(crate::i18n::tr(
                "Missing closing quote in file mask.",
            )));
        }
        if include.is_empty() && exclude.is_empty() && !source.is_empty() {
            return Err(io::Error::other(crate::i18n::tr(
                "Enter a file mask. Use * for all files.",
            )));
        }
        Ok(Self {
            source,
            bounds: None,
            include,
            exclude,
        })
    }

    pub(crate) fn matches(&self, name: &OsStr) -> bool {
        (self.include.is_empty() || self.include.iter().any(|p| matches_mask(p, name)))
            && !self.exclude.iter().any(|p| matches_mask(p, name))
    }
}

pub(crate) fn matches_mask(mask: &str, name: &OsStr) -> bool {
    if mask.is_empty() || mask == "*" {
        return true;
    }
    let mut pattern = mask.as_bytes();
    let mut name = name.as_bytes();
    let mut star = None;
    while !name.is_empty() {
        match pattern.split_first() {
            Some((&b'*', rest)) => {
                if rest.is_empty() {
                    return true;
                }
                pattern = rest;
                star = Some((rest, name));
            }
            Some((&b'?', rest)) => {
                pattern = rest;
                name = next_character(name);
            }
            Some((&literal, rest)) if literal == name[0] => {
                pattern = rest;
                name = &name[1..];
            }
            _ => match star {
                Some((rest, tried)) if !tried.is_empty() => {
                    name = next_character(tried);
                    pattern = rest;
                    star = Some((rest, name));
                }
                _ => return false,
            },
        }
    }
    pattern.iter().all(|&byte| byte == b'*')
}

fn next_character(bytes: &[u8]) -> &[u8] {
    let length = if bytes[0].is_ascii() {
        1
    } else {
        bytes
            .utf8_chunks()
            .next()
            .and_then(|chunk| chunk.valid().chars().next())
            .map_or(1, char::len_utf8)
    };
    &bytes[length..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_exclude_rules_match_whole_names() {
        let mask = Masks::parse(r#"*.rs ; "a,b" , " a|b " | test*;*.bak"#.into()).unwrap();
        for name in ["lib.rs", "a,b", " a|b "] {
            assert!(mask.matches(OsStr::new(name)));
        }
        for name in ["test.rs", "lib.RS", "a", "a|b"] {
            assert!(!mask.matches(OsStr::new(name)));
        }
        let excludes = Masks::parse("|*.tmp".into()).unwrap();
        assert!(excludes.matches(OsStr::from_bytes(b"un\xff")));
        assert!(!excludes.matches(OsStr::new("data.tmp")));
        assert!(
            Masks::parse("*.*|".into())
                .unwrap()
                .matches(OsStr::new("README"))
        );
        for invalid in [r#""unclosed"#, "a|b|c", ",;", "|"] {
            assert!(Masks::parse(invalid.into()).is_err());
        }
    }
}
