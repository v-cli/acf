//! Shared formatting for metadata at the start of generated Markdown files.
use acf_core::{Result, err};
use chrono::NaiveDate;
use std::fmt::Write;

/// YAML 1.2 accepts JSON double-quoted strings. Escape extra Unicode line
/// breaks and non-printable characters so the scalar always stays on one line.
pub(crate) fn scalar(value: &str) -> String {
    let json = serde_json::json!(value).to_string();
    let mut quoted = String::with_capacity(json.len());
    for ch in json.chars() {
        match ch {
            '\u{007f}'..='\u{009f}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{feff}'
            | '\u{fffe}'
            | '\u{ffff}' => {
                write!(quoted, "\\u{:04x}", ch as u32).unwrap();
            }
            _ => quoted.push(ch),
        }
    }
    quoted
}

/// Require a caller's language attestation, not a guess from character ranges.
pub(crate) fn publication_language(language: &str) -> Result<()> {
    if language == "en" {
        Ok(())
    } else {
        Err(err(
            "invalid_input",
            "Review the English publication text and declare language en",
        ))
    }
}

/// Only use text already approved for the document, never private context.
pub(crate) fn summary(body: &str) -> String {
    const LIMIT: usize = 200;
    let normalized = body
        .lines()
        .filter(|line| {
            !line.trim_start().starts_with("# ") && !line.trim_start().starts_with("## ")
        })
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ");
    let normalized = if normalized.is_empty() {
        body.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        normalized
    };
    match normalized.char_indices().nth(LIMIT) {
        Some((end, _)) => format!("{}…", normalized[..end].trim_end()),
        None => normalized,
    }
}

pub(crate) fn frontmatter(fields: &str) -> String {
    format!("---\n{}\n---\n", fields.trim_end_matches('\n'))
}

/// Starter metadata for a named project document. No file is created.
pub fn document_frontmatter(
    title: &str,
    description: Option<&str>,
    date: NaiveDate,
) -> Result<String> {
    crate::text(title, 256)?;
    if title.contains(['\r', '\n']) {
        return Err(err("invalid_input", "Expected a single-line title"));
    }
    let description = if let Some(description) = description {
        crate::text(description, 4096)?;
        scalar(&summary(description))
    } else {
        "null".to_owned()
    };
    Ok(frontmatter(&format!(
        "title: {}\nkind: document\nsummary: {description}\ncreated_at: {}",
        scalar(title),
        scalar(&date.format("%Y-%m-%d").to_string()),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_is_one_line_and_unicode_safe() {
        let input = "项目: #1\n---\u{85}\u{2028} \"quoted\"";
        let encoded = scalar(input);
        assert_eq!(encoded.lines().count(), 1);
        assert!(!encoded.contains(['\u{85}', '\u{2028}']));
        assert_eq!(serde_json::from_str::<String>(&encoded).unwrap(), input);
        assert_eq!(
            summary("## Summary\n\n项目 说明\n Example  text"),
            "项目 说明 Example text"
        );
        let long = summary(&"项".repeat(210));
        assert_eq!(long.chars().count(), 201);
        assert!(long.ends_with('…'));
    }
}
