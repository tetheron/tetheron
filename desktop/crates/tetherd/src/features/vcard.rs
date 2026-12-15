// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal vCard 3.0 parser for the fields the phone exports
//! (docs/reference/protocol.md "Contacts"): `FN`, `N`, `TEL;TYPE=…`, `EMAIL`,
//! `PHOTO;ENCODING=b;TYPE=JPEG`, `X-TETHER-STARRED`.

use base64::Engine;
use tether_i18n::gettext;

/// Parsed contact card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedVcard {
    /// `FN`.
    pub full_name: String,
    /// `N` components: family, given, additional, prefix, suffix.
    pub name_parts: Option<[String; 5]>,
    /// `(type, number)`; type is `mobile|home|work|main|fax|pager|other|""`.
    pub phones: Vec<(String, String)>,
    /// `(type, address)`.
    pub emails: Vec<(String, String)>,
    /// Inline photo bytes and file extension (`jpg` / `png`).
    pub photo: Option<(Vec<u8>, &'static str)>,
    /// `X-TETHER-STARRED:1`.
    pub starred: bool,
}

impl ParsedVcard {
    /// Best display name: `FN`, else composed from `N`, else first phone or email.
    pub fn display_name(&self) -> String {
        let fnm = self.full_name.trim();
        if !fnm.is_empty() {
            return fnm.to_string();
        }
        if let Some([family, given, additional, prefix, suffix]) = &self.name_parts {
            let composed = [prefix, given, additional, family, suffix]
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !composed.is_empty() {
                return composed;
            }
        }
        if let Some((_, n)) = self.phones.first() {
            return n.clone();
        }
        if let Some((_, e)) = self.emails.first() {
            return e.clone();
        }
        // Translators: name of a contact that has no name, number or e-mail address.
        gettext("Unknown")
    }
}

/// Unfold continuation lines (RFC 2425 §5.8.1) and split into logical lines.
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = line.strip_prefix([' ', '\t']) {
            if let Some(last) = out.last_mut() {
                last.push_str(rest);
                continue;
            }
        }
        if !line.is_empty() {
            out.push(line.to_string());
        }
    }
    out
}

/// Split `NAME;PARAMS:VALUE` at the first `:` outside double quotes.
fn split_line(line: &str) -> Option<(&str, &str)> {
    let mut in_quotes = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => return Some((&line[..i], &line[i + 1..])),
            _ => {}
        }
    }
    None
}

/// Unescape a text value (`\n`, `\,`, `\;`, `\\`).
fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Split on unescaped `;`.
fn split_components(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = v.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ';' => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter().map(|s| unescape(&s)).collect()
}

/// Lowercase param tokens: `TYPE=CELL,VOICE;TYPE=pref` and bare 2.1-style `CELL`.
fn param_tokens(params: &str) -> Vec<String> {
    let mut out = Vec::new();
    for p in params.split(';').skip(1) {
        let (k, v) = match p.split_once('=') {
            Some((k, v)) => (k.trim().to_ascii_lowercase(), v),
            None => (String::new(), p),
        };
        if k.is_empty() || k == "type" {
            for t in v.split(',') {
                let t = t.trim().trim_matches('"').to_ascii_lowercase();
                if !t.is_empty() {
                    out.push(t);
                }
            }
        } else {
            out.push(format!(
                "{k}={}",
                v.trim().trim_matches('"').to_ascii_lowercase()
            ));
        }
    }
    out
}

fn pick_type(tokens: &[String]) -> String {
    for t in tokens {
        match t.as_str() {
            "cell" | "mobile" => return "mobile".into(),
            "home" => return "home".into(),
            "work" => return "work".into(),
            "main" => return "main".into(),
            "fax" | "work-fax" | "home-fax" => return "fax".into(),
            "pager" => return "pager".into(),
            "other" => return "other".into(),
            _ => {}
        }
    }
    String::new()
}

/// Parse the first vCard in `text`. Unknown properties are ignored; malformed
/// lines are skipped rather than failing the whole card.
pub fn parse_vcard(text: &str) -> ParsedVcard {
    let mut card = ParsedVcard::default();
    let mut inside = false;
    for line in unfold(text) {
        let Some((head, value)) = split_line(&line) else {
            continue;
        };
        let name_full = head.split(';').next().unwrap_or("").trim();
        // Strip a group prefix such as `item1.TEL`.
        let name = name_full
            .rsplit_once('.')
            .map(|(_, n)| n)
            .unwrap_or(name_full)
            .to_ascii_uppercase();
        match name.as_str() {
            "BEGIN" if value.trim().eq_ignore_ascii_case("VCARD") => {
                if inside {
                    break;
                }
                inside = true;
            }
            "END" if value.trim().eq_ignore_ascii_case("VCARD") => break,
            "FN" => card.full_name = unescape(value.trim()),
            "N" => {
                let parts = split_components(value);
                let mut arr: [String; 5] = Default::default();
                for (i, p) in parts.into_iter().take(5).enumerate() {
                    arr[i] = p.trim().to_string();
                }
                card.name_parts = Some(arr);
            }
            "TEL" => {
                let number = unescape(value.trim());
                if !number.is_empty() {
                    card.phones.push((pick_type(&param_tokens(head)), number));
                }
            }
            "EMAIL" => {
                let addr = unescape(value.trim());
                if !addr.is_empty() {
                    card.emails.push((pick_type(&param_tokens(head)), addr));
                }
            }
            "PHOTO" => {
                let tokens = param_tokens(head);
                let inline = tokens.iter().any(|t| {
                    t == "encoding=b" || t == "encoding=base64" || t == "base64" || t == "b"
                });
                if !inline {
                    continue;
                }
                let ext = if tokens.iter().any(|t| t == "png" || t == "image/png") {
                    "png"
                } else {
                    "jpg"
                };
                let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&compact) {
                    if !bytes.is_empty() {
                        card.photo = Some((bytes, ext));
                    }
                }
            }
            "X-TETHER-STARRED" => {
                card.starred = matches!(value.trim(), "1" | "true" | "TRUE");
            }
            _ => {}
        }
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Doe;Jane;Q.;Dr.;\r\nFN:Dr. Jane Q. Doe\r\nTEL;TYPE=CELL,VOICE,pref:+1 (555) 010-2000\r\nTEL;TYPE=WORK:555-3000\r\nitem1.EMAIL;TYPE=INTERNET;TYPE=HOME:jane@example.org\r\nPHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQ\r\n SkZJRg==\r\nX-TETHER-STARRED:1\r\nNOTE:Likes\\, commas\\; and \\n newlines\r\nEND:VCARD\r\n";

    #[test]
    fn parses_fields_and_folding() {
        let c = parse_vcard(CARD);
        assert_eq!(c.full_name, "Dr. Jane Q. Doe");
        assert_eq!(c.display_name(), "Dr. Jane Q. Doe");
        assert_eq!(
            c.name_parts.as_ref().unwrap(),
            &[
                "Doe".to_string(),
                "Jane".into(),
                "Q.".into(),
                "Dr.".into(),
                String::new()
            ]
        );
        assert_eq!(
            c.phones,
            vec![
                ("mobile".to_string(), "+1 (555) 010-2000".to_string()),
                ("work".to_string(), "555-3000".to_string())
            ]
        );
        assert_eq!(
            c.emails,
            vec![("home".to_string(), "jane@example.org".to_string())]
        );
        let (bytes, ext) = c.photo.unwrap();
        assert_eq!(ext, "jpg");
        assert_eq!(
            &bytes[..3],
            &[0xff, 0xd8, 0xff],
            "folded base64 decodes to JPEG magic"
        );
        assert!(c.starred);
    }

    #[test]
    fn display_name_fallbacks() {
        let c = parse_vcard("BEGIN:VCARD\nN:Smith;John;;;\nEND:VCARD\n");
        assert_eq!(c.display_name(), "John Smith");
        let c = parse_vcard("BEGIN:VCARD\nTEL;CELL:12345\nEND:VCARD\n");
        assert_eq!(c.display_name(), "12345");
        assert_eq!(c.phones[0].0, "mobile");
        let c = parse_vcard("BEGIN:VCARD\nEMAIL:a@b.c\nEND:VCARD\n");
        assert_eq!(c.display_name(), "a@b.c");
        assert_eq!(parse_vcard("garbage").display_name(), "Unknown");
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let c = parse_vcard(
            "BEGIN:VCARD\nFN:Ok\nno colon here\nTEL:\nPHOTO;ENCODING=b:!!!notbase64\nEND:VCARD\n",
        );
        assert_eq!(c.full_name, "Ok");
        assert!(c.phones.is_empty());
        assert!(c.photo.is_none());
    }
}
