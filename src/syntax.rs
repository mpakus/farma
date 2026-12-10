//! Bundled text grammars shared by the viewer and editor.
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use ratatui::style::Color;
use serde::Deserialize;
use two_face::re_exports::syntect::easy::ScopeRangeIterator;
use two_face::re_exports::syntect::parsing::{
    ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet,
};

static GRAMMARS: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
pub(crate) const MAX_LINE_BYTES: usize = 8 * 1024;
const NAMED_TXT_STEMS: &[&str] = &[
    "CMakeLists",
    "CMakeCache",
    "requirements",
    "todo",
    "done",
    "pb",
];

#[derive(Clone, Copy, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum HighlightKind {
    Comment,
    String,
    Keyword,
    Type,
    Number,
    Function,
}

#[derive(Clone, Debug)]
pub(crate) struct Highlight {
    pub(crate) range: Range<usize>,
    pub(crate) kind: HighlightKind,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Syntax(&'static SyntaxReference);

impl Syntax {
    pub(crate) fn detect(path: &Path, first_line: &str) -> Option<Self> {
        let basename = path.file_name().unwrap_or_default().to_string_lossy();
        let name = basename.as_ref();
        // Opening ordinary text (including multi-GiB logs saved as .txt) needs no grammar pack.
        if let Some((stem, ext)) = name.rsplit_once('.')
            && ext.eq_ignore_ascii_case("txt")
            && !stem.contains('.')
            && !NAMED_TXT_STEMS
                .iter()
                .any(|known| stem.eq_ignore_ascii_case(known))
        {
            return None;
        }
        // Try the complete name and compound suffixes (e.g. CMakeLists.txt and view.html.j2).
        let grammar = if name.starts_with("Dockerfile.") || name.starts_with("Containerfile.") {
            GRAMMARS.find_syntax_by_name("Dockerfile")
        } else if name.starts_with(".env.") {
            GRAMMARS.find_syntax_by_name("DotENV")
        } else {
            let suffixes = name.match_indices('.').map(|(i, _)| &name[i + 1..]);
            std::iter::once(name)
                .chain(suffixes)
                .filter(|s| !s.is_empty())
                .find_map(|suffix| {
                    let alias = match suffix {
                        "C" => "C++",
                        "h" => "C",
                        "M" => "Objective-C++",
                        "fs" => "F#",
                        "Containerfile" => "Dockerfile",
                        "jsonc" | "jsonl" | "ndjson" => "JSON",
                        "plist" | "csproj" | "fsproj" | "vbproj" | "xsl" => "XML",
                        "config" if path.ends_with(".git/config") => "Git Config",
                        "config" if path.ends_with(".ssh/config") => "SSH Config",
                        _ => return GRAMMARS.find_syntax_by_extension(suffix),
                    };
                    GRAMMARS.find_syntax_by_name(alias)
                })
        };
        let grammar = grammar.or_else(|| {
            let mut end = first_line.len().min(1024);
            while !first_line.is_char_boundary(end) {
                end -= 1;
            }
            let first = first_line[..end].lines().next()?;
            GRAMMARS.find_syntax_by_first_line(first)
        })?;
        (grammar.name != "Plain Text").then_some(Self(grammar))
    }

    pub(crate) fn name(self) -> &'static str {
        &self.0.name
    }

    pub(crate) fn state(self) -> LineState {
        LineState {
            syntax: self,
            parser: ParseState::new(self.0),
            scopes: ScopeStack::new(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct LineState {
    syntax: Syntax,
    parser: ParseState,
    scopes: ScopeStack,
}

impl LineState {
    pub(crate) fn highlight_line(&mut self, line: &str) -> Vec<Highlight> {
        if line.len() > MAX_LINE_BYTES {
            *self = self.syntax.state();
            return Vec::new();
        }
        let Ok(ops) = self.parser.parse_line(line, &GRAMMARS) else {
            *self = self.syntax.state();
            return Vec::new();
        };
        let mut spans: Vec<Highlight> = Vec::new();
        for (range, operation) in ScopeRangeIterator::new(&ops, line) {
            if self.scopes.apply(operation).is_err() {
                *self = self.syntax.state();
                return Vec::new();
            }
            if range.is_empty() {
                continue;
            }
            if let Some(kind) = self.scopes.as_slice().iter().rev().find_map(|&scope| {
                SCOPE_COLORS
                    .iter()
                    .find(|(prefix, _)| prefix.is_prefix_of(scope))
                    .map(|&(_, kind)| kind)
            }) {
                if let Some(last) = spans.last_mut()
                    && last.range.end == range.start
                    && last.kind == kind
                {
                    last.range.end = range.end;
                } else {
                    spans.push(Highlight { range, kind });
                }
            }
        }
        spans
    }
}

// Grammars use dotted TextMate scopes. A prefix covers all language-specific variants.
static SCOPE_COLORS: LazyLock<Vec<(Scope, HighlightKind)>> = LazyLock::new(|| {
    use HighlightKind::{Comment, Function, Keyword, Number, String, Type};
    [
        (Comment, "comment markup.quote"),
        (String, "string markup.raw markup.inserted markup.underline.link"),
        (Number, "constant markup.changed"),
        (Function, "entity.name.function support.function variable.function markup.heading entity.name.section"),
        (Type, "entity.name entity.other.attribute-name support.type support.class storage.type variable.parameter"),
        (Keyword, "keyword storage support.constant variable.language markup.bold markup.italic markup.deleted markup.error markup.warning punctuation.definition.tag"),
    ]
    .into_iter()
    .flat_map(|(kind, names)| {
        names.split_whitespace().map(move |name| (Scope::new(name).expect("valid built-in scope"), kind))
    })
    .collect()
});

impl HighlightKind {
    pub(crate) fn color(self) -> Color {
        // Light foregrounds stay distinct on the classic navy panel in both screens.
        match self {
            Self::Comment => Color::Rgb(172, 180, 198),
            Self::String => Color::Rgb(152, 240, 152),
            Self::Keyword => Color::Rgb(255, 157, 240),
            Self::Type => Color::Rgb(124, 203, 255),
            Self::Number => Color::Rgb(255, 218, 112),
            Self::Function => Color::Rgb(255, 187, 139),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn common_code_and_document_formats_produce_token_colors() {
        for (filename, line, token) in [
            ("example.c", "int x = 42;\n", "42"),
            ("example.cpp", "auto x = 42;\n", "42"),
            ("example.cs", "return 42;\n", "42"),
            ("Example.java", "return 42;\n", "42"),
            ("example.kt", "val x = 42\n", "42"),
            ("example.swift", "let x = 42\n", "42"),
            ("example.go", "package main\n", "package"),
            ("example.rs", "fn run() {}\n", "run"),
            ("example.PY", "def run():\n", "def"),
            ("example.rb", "def run\n", "def"),
            ("example.ex", "defmodule Example do\n", "defmodule"),
            ("example.lua", "return 42\n", "42"),
            ("example.php", "<?php echo 42;\n", "42"),
            ("example.js", "const x = 42;\n", "42"),
            ("example.ts", "let x: number = 42;\n", "42"),
            ("example.tsx", "const x = <b>hello</b>;\n", "const"),
            ("example.sh", "echo \"hello\"\n", "hello"),
            ("example.ps1", "Write-Host \"hello\"\n", "hello"),
            ("query.sql", "SELECT * FROM users;\n", "SELECT"),
            ("doc.html", "<p>hello</p>\n", "p"),
            ("doc.xml", "<item>hello</item>\n", "item"),
            ("style.css", "a { color: red; }\n", "color"),
            ("doc.md", "# Heading\n", "Heading"),
            ("a.json", "{\"count\": 42}\n", "42"),
            ("a.yml", "enabled: true\n", "true"),
            ("a.toml", "count = 42\n", "42"),
            ("a.ini", "count = 42\n", "count"),
            ("a.csv", "one,two,three\n", "two"),
            ("a.diff", "+added line\n", "added"),
            ("app.log", "2025-01-04 15:49:02 ERROR test\n", "ERROR"),
            ("a.jsonc", "// comment\n", "comment"),
            ("query.graphql", "query Example { name }\n", "query"),
            ("Dockerfile", "FROM alpine\n", "FROM"),
            (".env.production", "PORT=\"8080\"\n", "8080"),
        ] {
            let grammar = Syntax::detect(Path::new(filename), line).unwrap();
            let at = line.find(token).unwrap();
            let spans = grammar.state().highlight_line(line);
            assert!(
                spans.iter().any(|s| s.range.contains(&at)),
                "{filename}: {token} in {spans:?}"
            );
            assert!(
                spans
                    .windows(2)
                    .all(|pair| pair[0].range.end <= pair[1].range.start)
            );
        }
    }

    #[test]
    fn detects_special_names_compound_extensions_and_shebangs() {
        for (name, first, language) in [
            ("Cargo.lock", "", "TOML"),
            (".git/config", "", "Git Config"),
            (".bashrc", "", "Bourne Again Shell (bash)"),
            ("Makefile", "", "Makefile"),
            ("Containerfile.release", "", "Dockerfile"),
            ("CMakeLists.txt", "", "CMake"),
            ("header.h.in", "", "CMake C Header"),
            ("views/base.html.j2", "", "HTML (Jinja2)"),
            ("sample.jsonl", "", "JSON"),
            ("Info.plist", "", "XML"),
            ("script", "#!/usr/bin/env python3", "Python"),
            ("script", "#!/usr/bin/env -S python3 -u", "Python"),
            ("script", "#!/bin/bash", "Bourne Again Shell (bash)"),
        ] {
            assert_eq!(
                Syntax::detect(Path::new(name), first).map(Syntax::name),
                Some(language),
                "{name}"
            );
        }
        assert!(Syntax::detect(Path::new("notes.txt"), "ordinary text").is_none());
        assert!(Syntax::detect(Path::new("notes.unknown"), "ordinary text").is_none());

        // Keep the ordinary .txt fast path in sync with special filenames in the bundle.
        for grammar in GRAMMARS.syntaxes() {
            for name in &grammar.file_extensions {
                if name.to_ascii_lowercase().ends_with(".txt") {
                    assert!(Syntax::detect(Path::new(name), "").is_some(), "{name}");
                }
            }
        }
        let filename = std::ffi::OsStr::from_bytes(b"non-utf8-\xff.py");
        assert_eq!(
            Syntax::detect(Path::new(filename), "").map(Syntax::name),
            Some("Python")
        );
    }
}
