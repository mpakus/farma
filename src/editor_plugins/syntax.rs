use std::cmp::Reverse;
use std::ops::Range;
use std::time::{Duration, Instant};

use tree_sitter::{
    InputEdit, ParseOptions, Parser, Point, Query, QueryCursor, QueryCursorOptions,
    StreamingIterator, Tree,
};

use super::{Highlight, HighlightKind, MAX_SPANS};

pub(super) struct RustSyntax {
    parser: Parser,
    query: Query,
    tree: Option<Tree>,
    previous: String,
    revision: Option<u64>,
    slices: u8,
}

impl RustSyntax {
    pub(super) fn new() -> Option<Self> {
        let language = tree_sitter_rust::LANGUAGE.into();
        let patterns = format!(
            "{}\n[(integer_literal) (float_literal)] @number",
            tree_sitter_rust::HIGHLIGHTS_QUERY
        );
        let mut parser = Parser::new();
        parser.set_language(&language).ok()?;
        Some(Self {
            parser,
            query: Query::new(&language, &patterns).ok()?,
            tree: None,
            previous: String::new(),
            revision: None,
            slices: 0,
        })
    }

    pub(super) fn clear(&mut self) {
        if self.revision.take().is_some() {
            self.tree = None;
            self.previous = String::new();
            self.parser.reset();
            self.slices = 0;
        }
    }

    pub(super) fn has_pending(&self) -> bool {
        self.slices != 0
    }

    pub(super) fn highlight(
        &mut self,
        text: &str,
        revision: u64,
        viewport: Range<usize>,
    ) -> Vec<Highlight> {
        let deadline = Instant::now() + Duration::from_millis(12);
        if self.revision != Some(revision) {
            if self.has_pending() {
                self.parser.reset();
                self.tree = None;
            }
            if let Some(tree) = &mut self.tree {
                tree.edit(&changed_range(&self.previous, text));
            }
            text.clone_into(&mut self.previous);
            self.revision = Some(revision);
            self.slices = 40;
        }
        if self.has_pending() {
            let parsed = self.parser.parse_with_options(
                &mut |offset, _| text.as_bytes().get(offset..).unwrap_or_default(),
                self.tree.as_ref(),
                Some(ParseOptions::new().progress_callback(&mut |_| Instant::now() >= deadline)),
            );
            if let Some(tree) = parsed {
                self.tree = Some(tree);
                self.slices = 0;
            } else {
                self.slices -= 1;
                if self.slices == 0 {
                    self.tree = None;
                    self.parser.reset();
                }
                return Vec::new();
            }
        }
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let mut cursor = QueryCursor::new();
        cursor.set_match_limit(128);
        cursor.set_byte_range(viewport);
        let mut expired = |_: &tree_sitter::QueryCursorState| Instant::now() >= deadline;
        let mut captures = cursor.captures_with_options(
            &self.query,
            tree.root_node(),
            text.as_bytes(),
            QueryCursorOptions::new().progress_callback(&mut expired),
        );
        let mut highlights = Vec::new();
        while let Some((matched, index)) = captures.next() {
            let capture = matched.captures[*index];
            let name = self.query.capture_names()[capture.index as usize];
            let kind = match name.split('.').next().unwrap_or(name) {
                "comment" => HighlightKind::Comment,
                "constant" | "number" => HighlightKind::Number,
                "function" => HighlightKind::Function,
                "keyword" => HighlightKind::Keyword,
                "string" => HighlightKind::String,
                "type" | "constructor" => HighlightKind::Type,
                _ => continue,
            };
            highlights.push(Highlight {
                range: capture.node.byte_range(),
                kind,
            });
            if highlights.len() >= MAX_SPANS {
                break;
            }
        }
        highlights.sort_unstable_by_key(|span| (span.range.start, Reverse(span.range.end)));
        let mut end = 0;
        highlights.retain(|span| {
            if span.range.start < end || span.range.is_empty() {
                return false;
            }
            end = span.range.end;
            true
        });
        highlights
    }
}

fn changed_range(old: &str, new: &str) -> InputEdit {
    let mut start = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let mut suffix = old[start..]
        .bytes()
        .rev()
        .zip(new[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    let old_end = old.len() - suffix;
    let new_end = new.len() - suffix;
    InputEdit {
        start_byte: start,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: point(&old[..start]),
        old_end_position: point(&old[..old_end]),
        new_end_position: point(&new[..new_end]),
    }
}

fn point(prefix: &str) -> Point {
    Point {
        row: prefix.bytes().filter(|&byte| byte == b'\n').count(),
        column: prefix.rsplit('\n').next().map_or(0, str::len),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_edit_updates_highlights_below_the_previous_line() {
        let mut syntax = RustSyntax::new().unwrap();
        let old = "/* α */\nfn second() -> i32 { 12 }\n";
        let colors = syntax.highlight(old, 1, old.find("fn").unwrap()..old.len());
        assert!(
            colors
                .iter()
                .any(|span| span.kind == HighlightKind::Keyword)
        );
        assert!(colors.iter().any(|span| span.kind == HighlightKind::Number));
        let new = "/* γ\nfn second() -> i32 { 12 }\n*/";
        let colors = syntax.highlight(new, 2, new.find("fn").unwrap()..new.len());
        assert_eq!(colors.len(), 1);
        assert_eq!(colors[0].kind, HighlightKind::Comment);
    }
}
