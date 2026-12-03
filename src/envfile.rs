//! Reading and writing `.env` files. Reading mirrors the Node CLI and the
//! server's `App\Support\EnvFile::parse`, so values such as multi-line PEM keys
//! round-trip; writing produces values Laravel's parser (vlucas/phpdotenv)
//! reads back unchanged.

use regex::Regex;

/// One `KEY=value` assignment, with the value unquoted and unescaped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub value: String,
}

/// Unescapes the inside of a double-quoted value: `\n`, `\r`, `\t`, `\"`,
/// `\\` and `\$`. Any other backslash is kept.
fn unescape_double_quoted(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let replacement = match chars.peek() {
            Some('n') => '\n',
            Some('r') => '\r',
            Some('t') => '\t',
            Some('"') => '"',
            Some('\\') => '\\',
            Some('$') => '$',
            _ => {
                out.push('\\');
                continue;
            }
        };
        out.push(replacement);
        chars.next();
    }
    out
}

/// Strips matching quotes from a raw value. Double-quoted values are
/// unescaped, single-quoted ones are literal, unquoted ones are trimmed.
pub fn parse_value(value: &str) -> String {
    let bytes = value.as_bytes();
    let quoted = |q: u8| bytes.len() > 1 && bytes[0] == q && bytes[bytes.len() - 1] == q;

    if quoted(b'"') {
        unescape_double_quoted(&value[1..value.len() - 1])
    } else if quoted(b'\'') {
        value[1..value.len() - 1].to_string()
    } else {
        value.trim().to_string()
    }
}

/// Parses `.env` content into ordered assignments, skipping comments and
/// blank lines. Quoted values may span several lines.
pub fn parse(content: &str) -> Vec<Entry> {
    let chars: Vec<char> = content.chars().collect();
    let len = chars.len();
    let mut out = Vec::new();
    let mut i = 0;

    let past_newline = |mut idx: usize| {
        if idx < len && chars[idx] == '\r' {
            idx += 1;
        }
        if idx < len && chars[idx] == '\n' {
            idx += 1;
        }
        idx
    };

    while i < len {
        while i < len && (chars[i] == ' ' || chars[i] == '\t') {
            i += 1;
        }
        if i >= len {
            break;
        }
        if chars[i] == '\n' || chars[i] == '\r' {
            i = past_newline(i);
            continue;
        }
        if chars[i] == '#' {
            while i < len && chars[i] != '\n' {
                i += 1;
            }
            i = past_newline(i);
            continue;
        }

        let key_start = i;
        while i < len && chars[i] != '=' && chars[i] != '\n' {
            i += 1;
        }
        if i >= len || chars[i] != '=' {
            i = past_newline(i);
            continue;
        }
        let key = chars[key_start..i]
            .iter()
            .collect::<String>()
            .trim_end()
            .to_string();
        i += 1;
        while i < len && (chars[i] == ' ' || chars[i] == '\t') {
            i += 1;
        }

        let value = if i < len && (chars[i] == '"' || chars[i] == '\'') {
            let quote = chars[i];
            i += 1;
            let start = i;
            // Find the closing quote; inside double quotes a backslash escapes
            // the next character.
            while i < len && chars[i] != quote {
                if quote == '"' && chars[i] == '\\' && i + 1 < len {
                    i += 1;
                }
                i += 1;
            }
            let inner: String = chars[start..i.min(len)].iter().collect();
            i = (i + 1).min(len);
            while i < len && chars[i] != '\n' {
                i += 1;
            }
            if quote == '"' {
                unescape_double_quoted(&inner)
            } else {
                inner
            }
        } else {
            let start = i;
            while i < len && chars[i] != '\n' {
                i += 1;
            }
            chars[start..i]
                .iter()
                .collect::<String>()
                .trim()
                .to_string()
        };

        i = past_newline(i);
        if !key.is_empty() {
            out.push(Entry { key, value });
        }
    }

    out
}

/// Formats a value for writing so both Laravel's parser (vlucas/phpdotenv)
/// and this one read it back unchanged:
/// - simple values (letters, digits and `_-./:@+,%~^*!?=`) stay unquoted, so
///   `base64:...=` keys and URLs look as they always have;
/// - other single-line values without a `'` are single-quoted, which is
///   fully literal (no `$` expansion, no escapes);
/// - anything else (newlines, `'`) is double-quoted with `\`, `"` and `$`
///   escaped, because double quotes expand `${VAR}`.
pub fn format_value(value: &str) -> String {
    let simple = |c: char| c.is_ascii_alphanumeric() || "_-./:@+,%~^*!?=".contains(c);
    if value.chars().all(simple) {
        return value.to_string();
    }
    if !value.contains(['\n', '\r', '\'']) {
        return format!("'{value}'");
    }
    let escaped = value
        .replace('\\', r"\\")
        .replace('"', r#"\""#)
        .replace('$', r"\$");
    format!("\"{escaped}\"")
}

/// Matches an existing assignment for `key` at the start of a line,
/// including a quoted value that spans several lines.
pub fn assignment_regex(key: &str) -> Regex {
    let pattern = format!(
        r#"(?m)^{}=(?:"(?:[^"\\]|\\.)*"|'[^']*'|[^\n]*)"#,
        regex::escape(key)
    );
    Regex::new(&pattern).expect("escaped key makes a valid pattern")
}

/// Sets `key` to `value` in `.env` content, replacing an existing assignment
/// in place or appending a new line.
pub fn set(content: &str, key: &str, value: &str) -> String {
    let line = format!("{key}={}", format_value(value));
    let re = assignment_regex(key);
    if re.is_match(content) {
        re.replace(content, regex::NoExpand(&line)).into_owned()
    } else {
        let separator = if content.is_empty() || content.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!("{content}{separator}{line}\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRICKY_VALUES: &[&str] = &[
        "plain",
        "base64:Zm9vYmFy+/=",
        "https://x.test/a?b=1",
        "with \"quotes\"",
        "multi\nline\nPEM",
        "back\\slash",
        " padded ",
        "a=b#c",
        "Acme Storefront (staging)",
        "cost $5 and ${HOME}",
        "it's $5",
        "it's\nmulti $HOME \\ \"q\"",
        "-----BEGIN PRIVATE KEY-----\nMIIEvQ+/=\n-----END PRIVATE KEY-----\n",
    ];

    #[test]
    fn parse_value_unquotes_and_expands() {
        assert_eq!(parse_value("\"hello\\nworld\""), "hello\nworld");
        assert_eq!(parse_value("'hello\\nworld'"), "hello\\nworld");
        assert_eq!(
            parse_value("\"-----BEGIN-----\nABC\n-----END-----\""),
            "-----BEGIN-----\nABC\n-----END-----"
        );
        assert_eq!(parse_value("\"cost \\$5\""), "cost $5");
        assert_eq!(parse_value("  bare  "), "bare");
        assert_eq!(parse_value("\""), "\"");
    }

    #[test]
    fn parses_multiline_pem_keys() {
        let env = "PASSPORT_PRIVATE_KEY=\"-----BEGIN RSA PRIVATE KEY-----\nMIIBOgIBAAJBAKj==\n-----END RSA PRIVATE KEY-----\"\n\nOTHER=ok";
        assert_eq!(
            parse(env),
            vec![
                Entry {
                    key: "PASSPORT_PRIVATE_KEY".into(),
                    value: "-----BEGIN RSA PRIVATE KEY-----\nMIIBOgIBAAJBAKj==\n-----END RSA PRIVATE KEY-----".into()
                },
                Entry { key: "OTHER".into(), value: "ok".into() },
            ]
        );
    }

    #[test]
    fn parses_single_quoted_multiline_values_verbatim() {
        let env = "PUB='-----BEGIN PUBLIC KEY-----\nABC\n-----END PUBLIC KEY-----'";
        assert_eq!(
            parse(env)[0].value,
            "-----BEGIN PUBLIC KEY-----\nABC\n-----END PUBLIC KEY-----"
        );
    }

    #[test]
    fn skips_comments_and_blank_lines() {
        assert_eq!(
            parse("# top\n\nFOO=bar\n#tail"),
            vec![Entry {
                key: "FOO".into(),
                value: "bar".into()
            }]
        );
    }

    #[test]
    fn formats_values_for_laravel() {
        assert_eq!(format_value("hello"), "hello");
        assert_eq!(format_value("base64:abc+/="), "base64:abc+/=");
        assert_eq!(format_value("https://x.test/a?b=1"), "https://x.test/a?b=1");
        assert_eq!(format_value(""), "");
        assert_eq!(
            format_value("Acme Storefront (staging)"),
            "'Acme Storefront (staging)'"
        );
        assert_eq!(format_value("cost $5 ${HOME}"), "'cost $5 ${HOME}'");
        assert_eq!(format_value(r#"say "hi" \ go"#), r#"'say "hi" \ go'"#);
        assert_eq!(format_value("a\nb"), "\"a\nb\"");
        assert_eq!(format_value("it's $5"), r#""it's \$5""#);
    }

    #[test]
    fn assignment_regex_matches_whole_assignments() {
        let re = assignment_regex("KEY");
        assert_eq!(
            re.find("KEY=\"line1\nline2\nline3\"\nNEXT=ok")
                .unwrap()
                .as_str(),
            "KEY=\"line1\nline2\nline3\""
        );
        assert_eq!(
            re.find("OTHER_KEY=foo\nKEY=bar").unwrap().as_str(),
            "KEY=bar"
        );
    }

    #[test]
    fn set_replaces_multiline_values_and_appends_new_keys() {
        assert_eq!(
            set("KEY=\"old1\nold2\"\nNEXT=ok", "KEY", "new"),
            "KEY=new\nNEXT=ok"
        );
        assert_eq!(set("A=1", "B", "two words"), "A=1\nB='two words'\n");
        assert_eq!(set("A=1\n", "B", "x$1"), "A=1\nB='x$1'\n");
        assert_eq!(set("", "B", "line1\nline2"), "B=\"line1\nline2\"\n");
    }

    #[test]
    fn written_values_parse_back_unchanged() {
        for value in TRICKY_VALUES {
            let content = set("", "K", value);
            assert_eq!(
                parse(&content)[0].value,
                *value,
                "round-trip of {value:?} via {content:?}"
            );
        }
    }

    /// Writes every tricky value to the file named by ENVAULT_DOTENV_SAMPLE
    /// (and the expected values beside it as JSON), so Laravel's parser can
    /// confirm it reads them back unchanged.
    #[test]
    #[ignore = "cross-check with phpdotenv: ENVAULT_DOTENV_SAMPLE=/path/.env cargo test -- --ignored"]
    fn write_sample_for_phpdotenv() {
        let path = std::env::var("ENVAULT_DOTENV_SAMPLE").expect("set ENVAULT_DOTENV_SAMPLE");
        let mut content = String::new();
        for (i, value) in TRICKY_VALUES.iter().enumerate() {
            content = set(&content, &format!("V{i}"), value);
        }
        std::fs::write(&path, content).unwrap();
        std::fs::write(
            format!("{path}.expected.json"),
            serde_json::to_string(TRICKY_VALUES).unwrap(),
        )
        .unwrap();
    }
}
