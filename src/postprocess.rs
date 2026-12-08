//! Cleans up what a model returns before it becomes ghost text.

use std::borrow::Cow;

use crate::prompt::Prompt;

fn normalize_newlines(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

pub fn clean(raw: &str, prompt: &Prompt<'_>, max_lines: u32) -> Option<String> {
    let prefix = prompt.document_prefix;
    let suffix = normalize_newlines(prompt.document_suffix);
    let raw = normalize_newlines(raw);
    let mut text = strip_code_fence(raw.trim_end());
    let caret_line = prefix.rsplit('\n').next().unwrap_or_default();
    let blank = caret_line.trim().is_empty();
    let after_comment = is_line_comment(caret_line, prompt.language)
        && suffix
            .split('\n')
            .next()
            .unwrap_or_default()
            .trim()
            .is_empty();

    // Remove the model's following context before the line cap can cut it in half.
    text = strip_suffix_echo(text, &suffix).trim_end();
    if text.is_empty() || (!suffix.trim().is_empty() && text.trim() == suffix.trim()) {
        return None;
    }
    if blank || after_comment {
        while let Some((line, rest)) = text.split_once('\n') {
            if !line.trim().is_empty() {
                break;
            }
            text = rest;
        }
    }

    let newline = if matches!(suffix, Cow::Owned(_)) || prefix.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut result = String::new();
    let indent = prompt.indent;
    // A model may indent its block from column zero or use document indentation.
    // Use its first code line as the reference, preserving nested relative offsets.
    let relative = (blank || after_comment) && !text.starts_with(indent);
    for (i, line) in text.split('\n').enumerate() {
        if max_lines != 0 && i >= max_lines as usize {
            break;
        }
        if i > 0 || after_comment {
            result.push_str(newline);
        }
        if line.trim().is_empty() {
            continue;
        }
        if i == 0 && blank {
            result.push_str(line.strip_prefix(indent).unwrap_or(line));
        } else {
            if relative
                || (i > 0
                    && !blank
                    && !after_comment
                    && !line.starts_with([' ', '\t', '}', ')', ']']))
            {
                result.push_str(indent);
            }
            result.push_str(line);
        }
    }
    result.truncate(result.trim_end().len());
    (!result.is_empty()).then_some(result)
}

fn is_line_comment(line: &str, language: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("//")
        || (line.starts_with('#')
            && matches!(
                language,
                "python"
                    | "ruby"
                    | "shell"
                    | "shellscript"
                    | "bash"
                    | "sh"
                    | "yaml"
                    | "toml"
                    | "r"
                    | "powershell"
            ))
        || (line.starts_with("--") && matches!(language, "sql" | "lua" | "haskell"))
}

fn strip_code_fence(text: &str) -> &str {
    let trimmed = text.trim_start();
    if !trimmed.starts_with("```") {
        return text;
    }
    let Some((_, body)) = trimmed.split_once('\n') else {
        return "";
    };
    if let Some((code, end)) = body.rsplit_once('\n') {
        if end.trim() == "```" {
            return code;
        }
    }
    body
}

/// Strip an exact echo at a token boundary. Punctuation next to code is common
/// at the caret, but a coincidental overlap inside an identifier must survive.
fn strip_suffix_echo<'a>(text: &'a str, suffix: &str) -> &'a str {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    for (cut, first) in text
        .char_indices()
        .filter(|(cut, _)| text.len() - cut <= suffix.len())
    {
        let overlap = &text[cut..];
        let Some(rest) = suffix.strip_prefix(overlap) else {
            continue;
        };
        if word(first) && text[..cut].ends_with(word) {
            continue;
        }
        if overlap.ends_with(word) && rest.starts_with(word) {
            continue;
        }
        return &text[..cut];
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert(raw: &str, before: &str, after: &str, max_lines: u32) -> Option<String> {
        let prompt = Prompt {
            document_prefix: before,
            document_suffix: after,
            indent: crate::prompt::current_indent(before),
            language: "typescriptreact",
            ..crate::backend::test_prompt()
        };
        clean(raw, &prompt, max_lines)
    }

    #[test]
    fn jsx_after_comment_on_blank_line() {
        let jsx = "function Page() {\n  return (\n    <main />\n  );\n\n}";
        assert_eq!(
            insert(
                &format!("```tsx\n\n{jsx}\n```"),
                "// 写一个简单的页面\n\n",
                "",
                8
            )
            .as_deref(),
            Some(jsx)
        );
    }

    #[test]
    fn comment_eol_starts_next_line_and_counts_code_lines() {
        assert_eq!(
            insert(
                "\n\nif (ok) {\n  run();\n}",
                "\t// run conditionally",
                "\r\n",
                2
            )
            .as_deref(),
            Some("\r\n\tif (ok) {\r\n\t  run();")
        );
        assert_eq!(
            insert("run();", "// run", "", 2).as_deref(),
            Some("\nrun();")
        );
        assert_eq!(
            insert(" value", "const x =", "", 2).as_deref(),
            Some(" value")
        );
    }

    #[test]
    fn blank_caret_accounts_for_existing_indent_and_keeps_relative_offsets() {
        let expected = Some("if (x) {\r\n\t\trun();\r\n\r\n\t}");
        let before = "// implement\r\n\t";
        assert_eq!(
            insert("\nif (x) {\n\trun();\n\n}", before, "", 8).as_deref(),
            expected
        );
        assert_eq!(
            insert("\tif (x) {\r\n\t\trun();\r\n\r\n\t}", before, "", 8).as_deref(),
            expected
        );
    }

    #[test]
    fn strips_closers_and_multiple_suffix_lines_before_capping() {
        assert_eq!(
            insert("a + b\n}\nnext();", "{\r\n  ", "\r\n}\r\nnext();\r\n", 2).as_deref(),
            Some("a + b")
        );
        assert_eq!(
            insert("value);", "return f(", ");", 2).as_deref(),
            Some("value")
        );
        assert_eq!(insert("};", "", "};\n", 2), None);
        assert_eq!(insert("   \n", "", "", 2), None);
    }

    #[test]
    fn does_not_clip_partial_identifiers() {
        assert_eq!(insert("foo", "", "oo\n", 2).as_deref(), Some("foo"));
        assert_eq!(
            insert("return 名", "", "名称", 2).as_deref(),
            Some("return 名")
        );
    }
}
