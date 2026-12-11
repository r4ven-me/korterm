//! Conservative, local secret masking for user-reviewed terminal attachments. This is an extra
//! safety net, never a guarantee that all secrets are detected.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redaction {
    pub text: String,
    pub replacements: usize,
}

pub fn redact(source: &str) -> Redaction {
    let mut output: Vec<String> = Vec::new();
    let mut replacements = 0;
    let mut private_key = false;
    let mut key_body_start = None;
    for line in source.lines() {
        let upper = line.to_ascii_uppercase();
        if upper.contains("-----BEGIN ") && upper.contains("PRIVATE KEY-----") {
            key_body_start = None;
            private_key = true;
            replacements += 1;
            output.push("[REDACTED PRIVATE KEY]".to_string());
            continue;
        }
        let is_end = upper.contains("-----END ") && upper.contains("PRIVATE KEY-----");
        if private_key {
            if is_end {
                private_key = false;
            }
            continue;
        }
        if is_end {
            // The BEGIN line is out of view (a cut tail): mask the key body above this line.
            if let Some(start) = key_body_start.take() {
                output.truncate(start);
            }
            output.push("[REDACTED PRIVATE KEY]".to_string());
            replacements += 1;
            continue;
        }
        // Detect the body before token masking changes its base64 shape.
        if looks_like_key_body(line) {
            key_body_start.get_or_insert(output.len());
        } else {
            key_body_start = None;
        }
        let (line, count) = redact_line(line);
        replacements += count;
        output.push(line);
    }
    Redaction {
        text: output.join("\n"),
        replacements,
    }
}

/// A possible base64 line immediately before a PEM end marker.
fn looks_like_key_body(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty()
        && line
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

/// Shell history can contain credentials as arguments or in URLs as well as in assignments.
pub fn redact_command(command: &str) -> String {
    const VALUE: &str = r#""(?:\\.|[^"\\])*"|'[^']*'|[^\s;|&"']+"#;
    const RULES: [(&str, &str); 5] = [
        (
            r"(?i)([a-z][a-z0-9+.-]*://[^\s/:@]+:)[^@\s/]+(@)",
            "${1}[REDACTED]$2",
        ),
        (
            r"(?i)(--(?:pass(?:word|wd|phrase)?|token|secret|api[-_]?key|access[-_]?key)(?:[ \t]+|=))(?:VALUE)",
            "${1}[REDACTED]",
        ),
        (
            r"(?i)(\b(?:mysql|mariadb|sshpass)\b[^;\n|&]*?[ \t]-p[ \t]*)(?:VALUE)",
            "${1}[REDACTED]",
        ),
        (r#"(?i)(\bbearer[ \t]+)[^\s"';|&]+"#, "${1}[REDACTED]"),
        (
            r"(?i)(\b(?:password|passwd|token|secret|api[-_]?key|access[-_]?key)[ \t]*=[ \t]*)(?:VALUE)",
            "${1}[REDACTED]",
        ),
    ];
    static PATTERNS: std::sync::OnceLock<Vec<(regex_lite::Regex, &str)>> =
        std::sync::OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        RULES
            .iter()
            .map(|(pattern, replacement)| {
                (
                    regex_lite::Regex::new(&pattern.replace("VALUE", VALUE))
                        .expect("valid redaction rule"),
                    *replacement,
                )
            })
            .collect()
    });
    let mut masked = std::borrow::Cow::Borrowed(command);
    for (pattern, replacement) in patterns {
        if let std::borrow::Cow::Owned(next) = pattern.replace_all(&masked, *replacement) {
            masked = std::borrow::Cow::Owned(next);
        }
    }
    redact(&masked).text
}

fn redact_line(line: &str) -> (String, usize) {
    let lower = line.to_ascii_lowercase();
    if let Some(at) = lower.find("bearer ") {
        let start = at + "bearer ".len();
        let end = line[start..]
            .find(char::is_whitespace)
            .map_or(line.len(), |offset| start + offset);
        if end > start {
            return (format!("{}[REDACTED]{}", &line[..start], &line[end..]), 1);
        }
    }

    for delimiter in ['=', ':'] {
        if let Some(at) = line.find(delimiter) {
            let key = line[..at]
                .trim()
                .to_ascii_lowercase()
                .replace(['-', '_', ' '], "");
            if [
                "password",
                "passwd",
                "token",
                "apikey",
                "secret",
                "accesskey",
            ]
            .iter()
            .any(|name| key.ends_with(name))
                && !line[at + delimiter.len_utf8()..].trim().is_empty()
            {
                return (format!("{}{} [REDACTED]", &line[..at], delimiter), 1);
            }
        }
    }

    let mut output = String::with_capacity(line.len());
    let mut run = String::new();
    let mut replacements = 0;
    let flush = |run: &mut String, output: &mut String, replacements: &mut usize| {
        if run.len() >= 32
            && run.chars().any(|ch| ch.is_ascii_alphabetic())
            && run.chars().any(|ch| ch.is_ascii_digit())
        {
            output.push_str("[REDACTED TOKEN]");
            *replacements += 1;
        } else {
            output.push_str(run);
        }
        run.clear();
    };
    for ch in line.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/') {
            run.push(ch);
        } else {
            flush(&mut run, &mut output, &mut replacements);
            output.push(ch);
        }
    }
    flush(&mut run, &mut output, &mut replacements);
    (output, replacements)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_private_key_tail_without_begin() {
        let body = "YWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4";
        let masked = redact(&format!(
            "ordinary output\n{body}\n{body}\n-----END PRIVATE KEY-----\nafter"
        ));
        assert_eq!(
            masked.text,
            "ordinary output\n[REDACTED PRIVATE KEY]\nafter"
        );
        assert!(masked.replacements > 0);
        assert_eq!(
            redact("ordinary output\nYWJj+ZGVm/Z2hp==\nZg==\n-----END PRIVATE KEY-----").text,
            "ordinary output\n[REDACTED PRIVATE KEY]"
        );
        assert_eq!(
            redact("ordinary output\n-----END PRIVATE KEY-----").text,
            "ordinary output\n[REDACTED PRIVATE KEY]"
        );
    }

    #[test]
    fn masks_command_credentials_in_urls_arguments_and_multiple_assignments() {
        assert_eq!(
            redact_command("psql postgres://admin:dbpass@db/prod"),
            "psql postgres://admin:[REDACTED]@db/prod"
        );
        assert_eq!(redact_command("mysql -pdbpass"), "mysql -p[REDACTED]");
        assert_eq!(
            redact_command("sshpass -p dbpass ssh host"),
            "sshpass -p [REDACTED] ssh host"
        );
        let masked = redact_command(
            r#"curl -H "Authorization: Bearer first" -d password=second --token "third credential""#,
        );
        for secret in ["first", "second", "third", "credential"] {
            assert!(!masked.contains(secret), "{masked}");
        }
        assert_eq!(masked.matches("[REDACTED]").count(), 3);
    }

    #[test]
    fn masks_common_assignments_bearer_tokens_and_private_keys() {
        let source = "user=alice\npassword=hunter2\nAuthorization: Bearer abcdefghijklmnop\n-----BEGIN PRIVATE KEY-----\nsecret body\n-----END PRIVATE KEY-----\nafter";
        let redacted = redact(source);
        assert!(redacted.text.contains("user=alice"));
        assert!(redacted.text.contains("password= [REDACTED]"));
        assert!(redacted.text.contains("Bearer [REDACTED]"));
        assert!(redacted.text.contains("[REDACTED PRIVATE KEY]"));
        assert!(!redacted.text.contains("hunter2"));
        assert!(!redacted.text.contains("secret body"));
        assert_eq!(redacted.replacements, 3);
    }

    #[test]
    fn masks_long_token_like_runs_but_not_normal_words() {
        let source = "build completed normally\nvalue sk_live_1234567890abcdefghijklmnop";
        let redacted = redact(source);
        assert!(redacted.text.contains("build completed normally"));
        assert!(redacted.text.contains("[REDACTED TOKEN]"));
        assert_eq!(redacted.replacements, 1);
    }
}
