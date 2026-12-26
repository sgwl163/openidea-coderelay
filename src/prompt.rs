//! Builds the text around the caret and decides whether a request is worth
//! making at all.

use std::borrow::Cow;

use openidea_plugin::Position;
use openidea_plugin::providers::Document;
use openidea_plugin::text;

use crate::config::{Config, Fim, Trigger, skip_rule};

/// Above this, a file is almost certainly generated or minified.
const MAX_FILE_BYTES: usize = 1_500_000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RelatedSnippet {
    pub path: String,
    pub text: String,
}

pub struct Prompt<'a> {
    pub related_snippets: Vec<RelatedSnippet>,
    pub document_prefix: &'a str,
    pub document_suffix: &'a str,
    pub path: &'a str,
    pub language: &'a str,
    /// Leading whitespace of the caret's line, including any outside the prefix window.
    pub indent: &'a str,
    pub fim: Fim,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SkipReason {
    Size,
    Language,
    FileRule(String),
    Position,
    Trigger,
    InsideWord,
}

fn file_check(doc: &Document, cfg: &Config) -> Result<(), SkipReason> {
    if doc.text.len() > MAX_FILE_BYTES {
        return Err(SkipReason::Size);
    }
    if !cfg.languages.is_empty()
        && !cfg
            .languages
            .iter()
            .any(|lang| lang == "*" || lang.eq_ignore_ascii_case(&doc.language))
    {
        return Err(SkipReason::Language);
    }
    if let Some(pattern) = skip_rule(&doc.path, &cfg.skip_globs) {
        return Err(SkipReason::FileRule(pattern.into()));
    }
    Ok(())
}

pub(crate) fn eligible(doc: &Document, cfg: &Config) -> bool {
    file_check(doc, cfg).is_ok()
}

pub fn build<'a>(doc: &'a Document, at: Position, cfg: &Config) -> Result<Prompt<'a>, SkipReason> {
    file_check(doc, cfg)?;
    let at = text::offset(&doc.text, at).ok_or(SkipReason::Position)?;
    let (before, after) = doc.text.split_at(at);
    let rest_of_line = after.split('\n').next().unwrap_or("");

    if !trigger_allows(before, rest_of_line, cfg.trigger) {
        return Err(SkipReason::Trigger);
    }
    if cfg.trigger != Trigger::Always && in_the_middle_of_a_word(before, after) {
        return Err(SkipReason::InsideWord);
    }

    Ok(Prompt {
        related_snippets: Vec::new(),
        document_prefix: tail(before, cfg.prefix_chars),
        document_suffix: head(after, cfg.suffix_chars),
        path: &doc.path,
        language: &doc.language,
        indent: current_indent(before),
        fim: cfg.fim.resolve(&cfg.model),
    })
}

pub(crate) fn current_indent(before: &str) -> &str {
    let line = before.rsplit('\n').next().unwrap_or_default();
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn trigger_allows(before: &str, rest_of_line: &str, trigger: Trigger) -> bool {
    let rest = rest_of_line.trim();
    let at_end = rest.is_empty();
    let closing = |c| ")]}>;,'\"`".contains(c);
    match trigger {
        Trigger::Smart => {
            at_end
                || before.is_empty()
                || before.ends_with(char::is_whitespace)
                || before.ends_with(['(', '[', '{', ','])
                || rest_of_line.starts_with(char::is_whitespace)
                || rest_of_line.starts_with([')', ']', '}', ',', ';'])
                || rest.chars().all(closing)
        }
        Trigger::LineEnd => at_end,
        Trigger::BeforePunctuation => at_end || rest.chars().all(closing),
        Trigger::Always => true,
    }
}

fn in_the_middle_of_a_word(before: &str, after: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    matches!((before.chars().next_back(), after.chars().next()), (Some(a), Some(b)) if word(a) && word(b))
}

impl<'a> Prompt<'a> {
    pub(crate) fn related_context(&self) -> String {
        let mut context = String::new();
        for snippet in &self.related_snippets {
            context.push_str("Related file: ");
            context.push_str(&snippet.path);
            context.push('\n');
            context.push_str(&snippet.text);
            context.push_str("\n\n");
        }
        context
    }

    pub fn completion_fields(&self) -> (Cow<'a, str>, &'a str) {
        let prefix = if self.related_snippets.is_empty() {
            Cow::Borrowed(self.document_prefix)
        } else {
            let mut context = self.related_context();
            context.push_str("File: ");
            context.push_str(self.path);
            context.push('\n');
            context.push_str(self.document_prefix);
            Cow::Owned(context)
        };
        let suffix = self.document_suffix;
        match self.fim {
            Fim::Qwen => (
                format!("<|fim_prefix|>{prefix}<|fim_suffix|>{suffix}<|fim_middle|>").into(),
                "",
            ),
            Fim::CodeLlama => (format!("<PRE>{prefix}<SUF>{suffix}<MID>").into(), ""),
            Fim::None | Fim::Auto => (prefix, suffix),
        }
    }
}

fn tail(s: &str, max: usize) -> &str {
    if max == 0 {
        return "";
    }
    s.char_indices()
        .rev()
        .nth(max - 1)
        .map_or(s, |(i, _)| &s[i..])
}

fn head(s: &str, max: usize) -> &str {
    s.char_indices().nth(max).map_or(s, |(i, _)| &s[..i])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use openidea_plugin::providers::Document;

    fn cfg() -> Config {
        Config {
            trigger: Trigger::BeforePunctuation,
            fim: Fim::None,
            skip_globs: vec![".env".into(), "**/node_modules/**".into()],
            ..Config::default()
        }
    }

    fn doc(text: &str) -> Document {
        Document {
            path: "/p/a.rs".into(),
            language: "rust".into(),
            version: 1,
            text: text.into(),
        }
    }

    #[test]
    fn prefix_window_keeps_unicode_boundaries() {
        assert_eq!(tail("ab中🙂", 0), "");
        assert_eq!(tail("ab中🙂", 2), "中🙂");
        assert_eq!(tail("中🙂", 2), "中🙂");
        assert_eq!(tail("中🙂", 3), "中🙂");
    }

    #[test]
    fn sends_prefix_and_suffix_at_the_end_of_a_line() {
        let document = doc("fn add(a: i32, b: i32) -> i32 {\n    \n}\n");
        let p = build(&document, Position::new(1, 4), &cfg()).unwrap();
        let (text, suffix) = p.completion_fields();
        assert_eq!(text, "fn add(a: i32, b: i32) -> i32 {\n    ");
        assert_eq!(suffix, "\n}\n");
    }

    #[test]
    fn smart_triggers_at_boundaries_and_preserves_the_document_context() {
        let config = Config::default();
        for marked in [
            "foo(│) // 注释",
            "// 写一个简单的页面\n\n│",
            "fn run() {\n    │\n}",
            "let result = compute()│",
            "return │value",
            "foo(│value)",
        ] {
            let (prefix, suffix) = marked.split_once('│').unwrap();
            let line = prefix.bytes().filter(|&byte| byte == b'\n').count();
            let column = prefix.rsplit('\n').next().unwrap().encode_utf16().count();
            let at = Position::new(line as u32, column as u32);
            let document = doc(&format!("{prefix}{suffix}"));
            let prompt = build(&document, at, &config).unwrap();
            assert_eq!(prompt.document_prefix, prefix);
            assert_eq!(prompt.document_suffix, suffix);
        }
        for (line, column) in [("foo", 2), ("名_字", 1), ("a==b", 2)] {
            assert!(build(&doc(line), Position::new(0, column), &config).is_err());
        }
    }

    #[test]
    fn stops_mid_word_and_outside_the_trigger() {
        assert!(
            build(&doc("let abc = d;"), Position::new(0, 5), &cfg()).is_err(),
            "mid-word"
        );
        assert!(
            build(&doc("call(x)"), Position::new(0, 6), &cfg()).is_ok(),
            "before `)`"
        );
        assert!(
            build(&doc("foo bar"), Position::new(0, 3), &cfg()).is_err(),
            "mid-line"
        );
        let mut line_end = cfg();
        line_end.trigger = Trigger::LineEnd;
        assert!(build(&doc("call(x)"), Position::new(0, 6), &line_end).is_err());
        assert!(build(&doc("call(x)\n"), Position::new(0, 7), &line_end).is_ok());

        let mut always = cfg();
        always.trigger = Trigger::Always;
        assert!(
            build(&doc("let abc = d;"), Position::new(0, 5), &always).is_ok(),
            "always may complete inside a word"
        );
    }

    #[test]
    fn never_sends_secret_or_generated_files() {
        let mut d = doc("let x = 1;\n");
        d.path = "/p/.env".into();
        assert!(build(&d, Position::new(1, 0), &cfg()).is_err());
        d.path = "/p/node_modules/a.js".into();
        assert!(build(&d, Position::new(1, 0), &cfg()).is_err());
        d.path = "/p/src/main.rs".into();
        assert!(build(&d, Position::new(1, 0), &cfg()).is_ok());
    }

    #[test]
    fn fim_templates_embed_the_suffix_in_the_prompt() {
        let mut c = cfg();
        c.model = "qwen2.5-coder:1.5b".into();
        c.fim = Fim::Qwen;
        let document = doc("let x = \n");
        let p = build(&document, Position::new(0, 8), &c).unwrap();
        let (text, suffix) = p.completion_fields();
        assert!(text.starts_with("<|fim_prefix|>let x = "));
        assert!(text.ends_with("<|fim_suffix|>\n<|fim_middle|>"));
        assert_eq!(suffix, "");
        assert_eq!(p.document_prefix, "let x = ");
    }

    #[test]
    fn the_language_filter_is_opt_in() {
        let mut c = cfg();
        c.languages = vec!["go".into()];
        assert!(build(&doc("let x = \n"), Position::new(1, 0), &c).is_err());
        c.languages = vec!["Rust".into()];
        assert!(build(&doc("let x = \n"), Position::new(1, 0), &c).is_ok());
        c.languages.clear();
        assert!(build(&doc("let x = \n"), Position::new(1, 0), &c).is_ok());
    }

    #[test]
    fn context_limits_are_honoured() {
        let mut c = cfg();
        c.trigger = Trigger::Always;
        c.prefix_chars = 5;
        c.suffix_chars = 2;
        let document = doc("abcdefghij---");
        let p = build(&document, Position::new(0, 10), &c).unwrap();
        assert_eq!(p.document_prefix, "fghij");
        assert_eq!(p.document_suffix, "--");
    }
}
