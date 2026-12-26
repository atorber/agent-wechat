//! Pure-Rust URL normalization, deduplication canonicalization, and domain
//! classification for the Links app.

use serde::{Deserialize, Serialize};

/// Broad category assigned to an indexed link based on its normalized host.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    WechatArticle,
    OnlineDoc,
    #[default]
    WebLink,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WechatArticle => "wechat_article",
            Self::OnlineDoc => "online_doc",
            Self::WebLink => "web_link",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "wechat_article" => Some(Self::WechatArticle),
            "online_doc" => Some(Self::OnlineDoc),
            "web_link" => Some(Self::WebLink),
            _ => None,
        }
    }
}

/// Output of normalizing a raw link URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalizedLink {
    pub normalized_url: String,
    pub domain: String,
    pub source_kind: SourceKind,
}

const ONLINE_DOC_DOMAINS: &[&str] = &[
    "feishu.cn",
    "larkoffice.com",
    "docs.qq.com",
    "kdocs.cn",
    "shimo.im",
    "yuque.com",
    "notion.so",
    "docs.google.com",
    "alidocs.dingtalk.com",
];

const WECHAT_ARTICLE_HOST: &str = "mp.weixin.qq.com";
const WECHAT_ARTICLE_ALLOWED_PARAMS: &[&str] = &["__biz", "mid", "idx", "sn"];
const TRACKING_PARAMS: &[&str] = &["spm", "chksm", "scene", "subscene", "clicktime"];

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

/// Classifies a lowercase hostname into a [`SourceKind`].
pub fn classify_domain(host: &str) -> SourceKind {
    let clean = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if clean.is_empty() {
        return SourceKind::WebLink;
    }
    if clean == WECHAT_ARTICLE_HOST {
        return SourceKind::WechatArticle;
    }
    if ONLINE_DOC_DOMAINS
        .iter()
        .any(|domain| host_matches(&clean, domain))
    {
        return SourceKind::OnlineDoc;
    }
    SourceKind::WebLink
}

fn is_tracking_param(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.starts_with("utm_") || TRACKING_PARAMS.contains(&lower.as_str())
}

fn split_authority(authority: &str) -> Option<(String, Option<&str>)> {
    if authority.is_empty() {
        return None;
    }
    // Strip optional userinfo (`user:pass@host`) if present.
    let host_port = match authority.rsplit_once('@') {
        Some((_, rest)) => rest,
        None => authority,
    };
    if host_port.is_empty() {
        return None;
    }
    if let Some(after_open) = host_port.strip_prefix('[') {
        let close = after_open.find(']')?;
        let ipv6 = &host_port[..=close + 1];
        let rest = &host_port[close + 2..];
        let port = match rest.strip_prefix(':') {
            Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => Some(p),
            Some(_) => return None,
            None if rest.is_empty() => None,
            None => return None,
        };
        return Some((ipv6.to_ascii_lowercase(), port));
    }
    let (raw_host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
        Some((_, _)) => return None,
        None => (host_port, None),
    };
    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || host
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'\\')
    {
        return None;
    }
    Some((host, port))
}

fn is_wechat_article_path(path: &str) -> bool {
    path == "/s" || path.starts_with("/s/")
}

fn normalize_query(host: &str, path: &str, query: &str) -> String {
    let mut pairs: Vec<(String, Option<&str>)> = Vec::new();
    let wechat_article_s = host == WECHAT_ARTICLE_HOST && is_wechat_article_path(path);

    for segment in query.split('&') {
        if segment.is_empty() {
            continue;
        }
        let (key, value) = match segment.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (segment, None),
        };
        if key.is_empty() {
            continue;
        }
        let lower_key = key.to_ascii_lowercase();
        if wechat_article_s {
            if WECHAT_ARTICLE_ALLOWED_PARAMS.contains(&lower_key.as_str()) {
                pairs.push((lower_key, value));
            }
        } else if !is_tracking_param(&lower_key) {
            pairs.push((key.to_string(), value));
        }
    }

    if wechat_article_s {
        pairs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    }

    pairs
        .into_iter()
        .map(|(k, v)| match v {
            Some(val) => format!("{k}={val}"),
            None => k,
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// Normalizes a raw URL for deduplication, extracts its lowercase domain, and
/// classifies its [`SourceKind`]. Never panics on malformed input.
pub fn normalize_url(raw: &str) -> NormalizedLink {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return NormalizedLink {
            normalized_url: String::new(),
            domain: String::new(),
            source_kind: SourceKind::WebLink,
        };
    }

    let Some((raw_scheme, rest)) = trimmed.split_once("://") else {
        return NormalizedLink {
            normalized_url: trimmed.to_string(),
            domain: String::new(),
            source_kind: SourceKind::WebLink,
        };
    };
    let scheme = raw_scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return NormalizedLink {
            normalized_url: trimmed.to_string(),
            domain: String::new(),
            source_kind: SourceKind::WebLink,
        };
    }

    let (without_fragment, fragment) = match rest.split_once('#') {
        Some((before, frag)) => (before, Some(frag)),
        None => (rest, None),
    };
    let (authority_and_path, raw_query) = match without_fragment.split_once('?') {
        Some((before, q)) => (before, Some(q)),
        None => (without_fragment, None),
    };
    let (authority, raw_path) = match authority_and_path.find('/') {
        Some(idx) => (&authority_and_path[..idx], &authority_and_path[idx..]),
        None => (authority_and_path, ""),
    };

    let Some((host, port)) = split_authority(authority) else {
        return NormalizedLink {
            normalized_url: trimmed.to_string(),
            domain: String::new(),
            source_kind: SourceKind::WebLink,
        };
    };

    let keep_port = match (scheme.as_str(), port) {
        ("http", Some("80")) | ("https", Some("443")) => None,
        (_, p) => p,
    };

    let query = raw_query
        .map(|q| normalize_query(&host, raw_path, q))
        .unwrap_or_default();

    // Keep hash-route fragments (`#/...`) only for root SPA paths; drop anchor
    // fragments such as `#rd`, `#wechat_redirect`, or `#section-1`.
    let keep_fragment = fragment
        .filter(|frag| frag.starts_with('/') && (raw_path.is_empty() || raw_path == "/"))
        .map(|frag| format!("#{frag}"));

    // Canonicalize lone trailing slash on root paths when there is no query/hash-route.
    let path = if raw_path == "/" && query.is_empty() && keep_fragment.is_none() {
        ""
    } else if raw_path.is_empty() && !query.is_empty() {
        "/"
    } else {
        raw_path
    };

    let mut normalized_url = String::with_capacity(trimmed.len());
    normalized_url.push_str(&scheme);
    normalized_url.push_str("://");
    normalized_url.push_str(&host);
    if let Some(p) = keep_port {
        normalized_url.push(':');
        normalized_url.push_str(p);
    }
    normalized_url.push_str(path);
    if !query.is_empty() {
        normalized_url.push('?');
        normalized_url.push_str(&query);
    }
    if let Some(frag) = keep_fragment {
        normalized_url.push_str(&frag);
    }

    let source_kind = classify_domain(&host);
    NormalizedLink {
        normalized_url,
        domain: host,
        source_kind,
    }
}
