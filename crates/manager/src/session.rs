//! What a browser knows that a site needs to see: cookies, the referring page, the browser name.

use std::sync::Arc;

use downriver_engine::reqwest::Url;
use downriver_engine::reqwest::cookie::Jar;
use downriver_engine::reqwest::header::{HeaderMap, HeaderValue, ORIGIN, REFERER, USER_AGENT};
use serde::{Deserialize, Serialize};

// No Debug on these two types: cookies must never end up in a log.

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Session {
    pub cookies: Vec<Cookie>,
    pub referrer: Option<String>,
    pub user_agent: Option<String>,
}

impl Session {
    pub fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let mut set = |name, value: &Option<String>| {
            if let Some(Ok(v)) = value.as_deref().map(HeaderValue::from_str) {
                headers.insert(name, v);
            }
        };
        set(USER_AGENT, &self.user_agent);
        set(REFERER, &self.referrer);
        headers
    }

    /// For requests a page's own scripts would make, such as those for the pieces of a video.
    /// Browsers add the page's origin then, and some servers insist on it.
    pub fn page_headers(&self, to: &Url) -> HeaderMap {
        let mut headers = self.headers();
        let page = self.referrer.as_deref().and_then(|r| r.parse::<Url>().ok());
        if let Some(page) = page
            && page.origin() != to.origin()
            && let Ok(origin) = HeaderValue::from_str(&page.origin().ascii_serialization())
        {
            headers.insert(ORIGIN, origin);
        }
        headers
    }

    /// A jar, rather than one fixed header, so that each cookie only goes to its own site
    /// even when a download redirects through several.
    pub fn jar(&self) -> Arc<Jar> {
        let jar = Jar::default();
        for c in &self.cookies {
            let unsafe_text = |s: &str| s.contains(|ch: char| ch == ';' || ch.is_control());
            if c.name.is_empty()
                || [&c.name, &c.value, &c.domain, &c.path]
                    .iter()
                    .any(|s| unsafe_text(s))
            {
                continue;
            }
            let domain = c.domain.trim_start_matches('.');
            let Ok(origin) = format!("https://{domain}/").parse::<Url>() else {
                continue;
            };
            let mut text = format!("{}={}; Path={}", c.name, c.value, c.path);
            if !c.host_only {
                text += &format!("; Domain={domain}");
            }
            if c.secure {
                text += "; Secure";
            }
            jar.add_cookie_str(&text, &origin);
        }
        Arc::new(jar)
    }

    /// Encrypts with the Windows account's key, so a copied list reveals no cookies.
    pub fn seal(&self) -> Option<String> {
        let sealed = protect(&serde_json::to_vec(self).ok()?, true)?;
        Some(sealed.iter().map(|b| format!("{b:02x}")).collect())
    }

    pub fn unseal(text: &str) -> Option<Self> {
        let bytes: Option<Vec<u8>> = (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
            .collect();
        serde_json::from_slice(&protect(&bytes?, false)?).ok()
    }
}

#[cfg(windows)]
fn protect(input: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    let data = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into().ok()?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: `data` borrows `input`, which Windows only reads. On success `out` is a buffer
    // of `cbData` bytes that is ours to copy and then free.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &data,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &data,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return None;
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Some(bytes)
    }
}

/// Without a way to encrypt, sessions are not kept at all.
#[cfg(not(windows))]
fn protect(_: &[u8], _: bool) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use downriver_engine::reqwest::cookie::CookieStore;

    fn cookie(name: &str, domain: &str, host_only: bool, secure: bool) -> Cookie {
        Cookie {
            name: name.into(),
            value: "secret".into(),
            domain: domain.into(),
            host_only,
            path: "/".into(),
            secure,
        }
    }

    fn sent(session: &Session, url: &str) -> String {
        let value = session.jar().cookies(&url.parse().unwrap());
        value
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default()
    }

    #[test]
    fn cookies_only_go_where_the_browser_would_send_them() {
        let one = |c| Session {
            cookies: vec![c],
            ..Default::default()
        };
        let host = one(cookie("a", "x.test", true, false));
        assert_eq!(sent(&host, "https://x.test/f"), "a=secret");
        assert_eq!(sent(&host, "https://cdn.x.test/f"), "");
        assert_eq!(sent(&host, "https://evil.test/f"), "");
        let site = one(cookie("a", ".x.test", false, true));
        assert_eq!(sent(&site, "https://cdn.x.test/f"), "a=secret");
        assert_eq!(sent(&site, "http://x.test/f"), "");
        assert_eq!(sent(&site, "https://notx.test/f"), "");
    }

    #[test]
    #[cfg(windows)]
    fn sealed_sessions_hide_cookies_and_open_again() {
        let session = Session {
            cookies: vec![cookie("a", "x.test", true, false)],
            ..Default::default()
        };
        let sealed = session.seal().unwrap();
        let hex: String = "secret".bytes().map(|b| format!("{b:02x}")).collect();
        assert!(!sealed.contains(&hex));
        assert_eq!(
            sent(&Session::unseal(&sealed).unwrap(), "https://x.test/"),
            "a=secret"
        );
        assert!(Session::unseal("00ff").is_none() && Session::unseal("é").is_none());
    }
}
