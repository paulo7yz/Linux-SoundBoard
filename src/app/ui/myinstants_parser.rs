use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedRegion {
    Br,
    Global,
    Recent,
}

impl FeedRegion {
    pub fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Global,
            2 => Self::Recent,
            _ => Self::Br,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Br => "Em alta (BR)",
            Self::Global => "Global (US)",
            Self::Recent => "Recentes",
        }
    }

    pub fn base_url(self) -> &'static str {
        match self {
            Self::Br => "https://www.myinstants.com/pt/index/br/",
            Self::Global => "https://www.myinstants.com/pt/index/us/",
            Self::Recent => "https://www.myinstants.com/pt/recent/",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstantItem {
    pub title: String,
    pub mp3_url: String,
    pub slug: String,
}

pub fn build_url(region: FeedRegion, query: &str, page: u32) -> (String, String) {
    let q = query.trim();
    let page = page.max(1);
    if q.is_empty() {
        let base = region.base_url();
        let url = if page > 1 {
            format!("{base}?page={page}")
        } else {
            base.to_string()
        };
        (url, region.label().to_string())
    } else {
        let encoded = percent_encode(q);
        let url = if page > 1 {
            format!("https://www.myinstants.com/pt/search/?name={encoded}&page={page}")
        } else {
            format!("https://www.myinstants.com/pt/search/?name={encoded}")
        };
        (url, format!("busca \"{q}\""))
    }
}

pub fn parse_instants(html: &str) -> Vec<InstantItem> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut pos = 0;

    let marker = "onclick=\"play('";
    while let Some(rel) = html[pos..].find(marker) {
        let start = pos + rel + marker.len();
        let Some(end_rel) = html[start..].find('\'') else {
            break;
        };
        let mp3_path = &html[start..start + end_rel];
        pos = start + end_rel;

        if !mp3_path.starts_with("/media/sounds/") || !mp3_path.ends_with(".mp3") {
            continue;
        }

        // Advance to a valid UTF-8 char boundary so accents/emojis never panic.
        let mut window_end = (pos + 1200).min(html.len());
        while window_end < html.len() && !html.is_char_boundary(window_end) {
            window_end += 1;
        }
        let window = &html[pos..window_end];

        let Some(cls_rel) = window.find("class=\"instant-link") else {
            continue;
        };
        let after_cls = &window[cls_rel..];
        let Some(gt_rel) = after_cls.find('>') else {
            continue;
        };
        let text_start = gt_rel + 1;
        let Some(lt_rel) = after_cls[text_start..].find("</a>") else {
            continue;
        };
        let raw_title = &after_cls[text_start..text_start + lt_rel];
        let title = decode_html_entities(raw_title.trim());
        if title.is_empty() {
            continue;
        }
        let mp3_url = format!("https://www.myinstants.com{mp3_path}");
        if !seen.insert(mp3_url.clone()) {
            continue;
        }
        let raw_slug = mp3_path
            .rsplit('/')
            .next()
            .unwrap_or("sound.mp3")
            .trim_end_matches(".mp3");
        let slug = sanitize_slug(raw_slug);
        items.push(InstantItem {
            title,
            mp3_url,
            slug,
        });
    }
    items
}

pub fn sanitize_slug(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        "sound".to_string()
    } else {
        out
    }
}

pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_portuguese_accents_emojis_and_entities() {
        let html = r#"
        <button onclick="play('/media/sounds/vine-boom.mp3', 'l1', 's1')"></button>
        <a href="/pt/instant/s1/" class="instant-link link-secondary">VINE BOOM &amp; 💥</a>
        <button onclick="play('/media/sounds/voce-e-chato.mp3', 'l2', 's2')"></button>
        <a href="/pt/instant/s2/" class="instant-link link-secondary">Você é chato &#39;demais&#39;</a>
        <button onclick="play('/media/sounds/vine-boom.mp3', 'l3', 's3')"></button>
        <a href="/pt/instant/s3/" class="instant-link link-secondary">DUPLICADO</a>
        "#;
        let items = parse_instants(html);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "VINE BOOM & 💥");
        assert_eq!(items[0].slug, "vine-boom");
        assert_eq!(items[1].title, "Você é chato 'demais'");
        assert_eq!(items[1].slug, "voce-e-chato");
    }

    #[test]
    fn handles_utf8_boundary_inside_window_without_panicking() {
        // Place a multi-byte 'ê' right across byte offset pos + 1200.
        let mut html = String::from(
            r#"<button onclick="play('/media/sounds/teste.mp3', 'l1', 's1')"></button>"#,
        );
        let pad_len = 1198 - (html.len() - html.find('\'').unwrap());
        html.push_str(&" ".repeat(pad_len.min(1100)));
        html.push_str("êêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêêê");
        html.push_str(r#"<a href="/pt/instant/s1/" class="instant-link">Você</a>"#);

        let items = parse_instants(&html);
        // Must not panic even when a multi-byte UTF-8 char straddles pos + 1200.
        assert!(items.is_empty());
    }

    #[test]
    fn builds_feed_and_search_urls_with_pagination() {
        assert_eq!(
            build_url(FeedRegion::Br, "", 1).0,
            "https://www.myinstants.com/pt/index/br/"
        );
        assert_eq!(
            build_url(FeedRegion::Br, "", 2).0,
            "https://www.myinstants.com/pt/index/br/?page=2"
        );
        assert_eq!(
            build_url(FeedRegion::Global, "", 1).0,
            "https://www.myinstants.com/pt/index/us/"
        );
        assert_eq!(
            build_url(FeedRegion::Recent, "", 3).0,
            "https://www.myinstants.com/pt/recent/?page=3"
        );
        assert_eq!(
            build_url(FeedRegion::Br, "vine boom", 2).0,
            "https://www.myinstants.com/pt/search/?name=vine%20boom&page=2"
        );
    }
}
