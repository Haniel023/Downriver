//! Picks a safe local file name. The input comes from the server, so it is untrusted.

use percent_encoding::percent_decode_str;

const MAX_BYTES: usize = 180;

pub fn choose(content_disposition: Option<&[u8]>, url: &reqwest::Url) -> String {
    content_disposition
        .and_then(|h| from_disposition(&String::from_utf8_lossy(h)))
        .or_else(|| {
            let last = url.path_segments()?.next_back()?;
            Some(percent_decode_str(last).decode_utf8_lossy().into_owned())
        })
        .map(|n| sanitize(&n))
        .unwrap_or_else(|| "download".into())
}

fn from_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    for (key, value) in params(header) {
        match key.as_str() {
            // RFC 5987 form: charset'language'percent-encoded. It wins over the plain form.
            "filename*" => {
                let mut parts = value.splitn(3, '\'');
                let charset = parts.next()?.to_ascii_lowercase();
                if let (Some(_), Some(encoded)) = (parts.next(), parts.next()) {
                    let raw: Vec<u8> = percent_decode_str(encoded).collect();
                    return Some(if charset == "iso-8859-1" {
                        raw.iter().map(|&b| b as char).collect()
                    } else {
                        String::from_utf8_lossy(&raw).into_owned()
                    });
                }
            }
            "filename" => plain = Some(value),
            _ => {}
        }
    }
    plain.filter(|n| !n.is_empty())
}

/// Splits `attachment; a=b; c="d;e"` into pairs, honouring quotes and escapes.
fn params(header: &str) -> Vec<(String, String)> {
    let mut parts = vec![String::new()];
    let (mut quoted, mut escaped) = (false, false);
    for c in header.chars() {
        let current = parts.last_mut().unwrap();
        if escaped {
            current.push(c);
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if c == ';' && !quoted {
            parts.push(String::new());
        } else {
            current.push(c);
        }
    }
    parts
        .iter()
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect()
}

pub fn sanitize(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        // Text-direction controls can disguise "exe" as another extension.
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let mut name = cleaned.trim().trim_end_matches(['.', ' ']).to_string();
    if name.is_empty() {
        return "download".into();
    }

    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    let numbered = |p: &str| {
        stem.strip_prefix(p).is_some_and(|r| {
            matches!(
                r,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    };
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered("COM")
        || numbered("LPT")
    {
        name.insert(0, '_');
    }

    if name.len() > MAX_BYTES {
        let ext = match name.rfind('.') {
            Some(i) if name.len() - i <= 16 => name[i..].to_string(),
            _ => String::new(),
        };
        let mut cut = MAX_BYTES - ext.len();
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name.truncate(cut);
        name.push_str(&ext);
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(cd: Option<&str>, url: &str) -> String {
        choose(cd.map(str::as_bytes), &url.parse().unwrap())
    }

    #[test]
    fn picks_names() {
        assert_eq!(
            pick(None, "https://x.test/a/My%20File.zip?x=1"),
            "My File.zip"
        );
        assert_eq!(pick(None, "https://x.test/"), "download");
        assert_eq!(
            pick(Some("attachment; filename=\"a;b.zip\""), "https://x.test/z"),
            "a;b.zip"
        );
        assert_eq!(
            pick(
                Some("attachment; filename=\"x.zip\"; filename*=UTF-8''na%C3%AFve.zip"),
                "https://x.test/z"
            ),
            "naïve.zip"
        );
        assert_eq!(pick(Some("inline"), "https://x.test/z.bin"), "z.bin");
    }

    #[test]
    fn neutralises_hostile_names() {
        assert_eq!(sanitize("..\\..\\Startup\\evil.exe"), "evil.exe");
        assert_eq!(sanitize("../../etc/passwd"), "passwd");
        assert_eq!(sanitize(".."), "download");
        assert_eq!(sanitize("con.txt"), "_con.txt");
        assert_eq!(sanitize("COM1"), "_COM1");
        assert_eq!(sanitize("file.txt:stream"), "file.txt_stream");
        assert_eq!(sanitize("a.exe. . "), "a.exe");
        assert_eq!(sanitize("cod\u{202e}gpj.exe"), "codgpj.exe");
        let long = sanitize(&format!("{}.zip", "é".repeat(400)));
        assert!(long.len() <= MAX_BYTES && long.ends_with(".zip"));
    }
}
