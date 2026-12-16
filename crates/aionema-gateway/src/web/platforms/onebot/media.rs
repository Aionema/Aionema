//! OneBot image references never grant access to arbitrary paths or websites.
//! Both HTTP callbacks and WS sessions use the authenticated adapter's image API.
use super::*;

pub(super) fn segment(kind: &str, data: &Value) -> InboundImage {
    let presentation = if matches!(kind, "sticker" | "mface") {
        Some(MediaPresentation::Sticker)
    } else {
        let subtype = data.get("sub_type").or_else(|| data.get("subType"));
        match subtype.and_then(|v| number(v).ok()).as_deref() {
            Some("1") => Some(MediaPresentation::Sticker),
            Some("0") => Some(MediaPresentation::Image),
            _ => None,
        }
    };
    let file = data["file"]
        .as_str()
        .filter(|v| !v.is_empty())
        .or_else(|| data["file_id"].as_str())
        .or_else(|| data["file_name"].as_str())
        .unwrap_or_default();
    let url = data["url"]
        .as_str()
        .filter(|v| !v.is_empty())
        .or_else(|| (file.starts_with("https://") || file.starts_with("http://")).then_some(file));
    let file = if let Some(encoded) = data["base64"].as_str().filter(|s| !s.is_empty()) {
        format!(
            "base64://{}",
            encoded.strip_prefix("base64://").unwrap_or(encoded)
        )
    } else {
        file.to_owned()
    };
    InboundImage::Onebot {
        file,
        url: url.map(str::to_owned),
        presentation,
    }
}

fn file_key(file: &str) -> bool {
    !file.is_empty()
        && file.len() <= 512
        && !file.starts_with('.')
        && !file.contains("..")
        && file.bytes().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'=' | b'+' | b'{' | b'}')
        })
}

fn inline(raw: &str, plain: bool) -> Option<Vec<u8>> {
    let encoded = if let Some(body) = raw.strip_prefix("base64://") {
        body
    } else if let Some(body) = raw.strip_prefix("data:image/") {
        body.split_once(";base64,")?.1
    } else if plain {
        raw
    } else {
        return None;
    };
    if encoded.is_empty() || encoded.len() > 4 * MAX_MEDIA.div_ceil(3) {
        return None;
    }
    let bytes = STANDARD.decode(encoded).ok()?;
    (bytes.len() <= MAX_MEDIA).then_some(bytes)
}

// Only QQ's image endpoints, never arbitrary subdomains or nonstandard ports.
// The signed query stays on the CDN request, outside the ledger and prompts.
fn qq_image(url: &Url) -> bool {
    if url.scheme() != "https" || url.port().is_some() {
        return false;
    }
    match url.host_str() {
        Some("multimedia.nt.qq.com.cn" | "multimedia.nt.qq.com") => {
            url.path() == "/download"
                && url
                    .query_pairs()
                    .any(|(key, value)| key == "fileid" && !value.is_empty())
        }
        Some("gchat.qpic.cn") => url.path().starts_with("/gchatpic_new/"),
        Some("c2cpicdw.qpic.cn" | "c2cpicdw.qpic.qq.com") => url.path().starts_with("/offpic_new/"),
        Some("gxh.vip.qq.com") => url.path().starts_with("/club/item/parcel/item/"),
        _ => false,
    }
}

fn url(raw: &str) -> Option<Url> {
    if raw.len() > 8192 || raw.chars().any(char::is_control) || raw.contains('\\') {
        return None;
    }
    let parsed = Url::parse(raw).ok()?;
    (matches!(parsed.scheme(), "https" | "http")
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.fragment().is_none())
    .then_some(parsed)
}

fn download(http: &Client, url: Url) -> Option<Vec<u8>> {
    // The platform client refuses redirects and adds no API credentials.
    let response = http.get(url).send().ok()?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|n| n > MAX_MEDIA as u64)
    {
        return None;
    }
    bytes(response, MAX_MEDIA).ok()
}

fn shared(root: &Path, file: &str) -> Option<Vec<u8>> {
    let candidate = root.join(file);
    // Reject remote Windows paths before any filesystem resolution. Unix
    // systems can legitimately spell /private/var as /var, so containment is
    // checked on the actual canonical file below.
    if (cfg!(windows) && !candidate.starts_with(root))
        || candidate
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return None;
    }
    let path = std::fs::canonicalize(candidate).ok()?;
    if !path.starts_with(root) {
        return None;
    }
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_MEDIA as u64 {
        return None;
    }
    let mut out = vec![];
    std::fs::File::open(path)
        .ok()?
        .take(MAX_MEDIA as u64 + 1)
        .read_to_end(&mut out)
        .ok()?;
    (out.len() <= MAX_MEDIA).then_some(out)
}

fn valid(content: &[u8]) -> bool {
    aionema_runtime::store::archive::validate_image(content).is_ok()
}

impl Onebot {
    fn allowed(&self, url: &Url) -> bool {
        self.origins.contains(&url.origin().ascii_serialization())
    }

    fn permitted_url(&self, mut target: Url) -> Option<Url> {
        if self.allowed(&target) {
            return Some(target);
        }
        // Some adapters still emit an HTTP image locator. Only the HTTPS
        // form of a recognized QQ image route may be fetched automatically.
        if target.scheme() == "http" && target.port().is_none() {
            target.set_scheme("https").ok()?;
        }
        qq_image(&target).then_some(target)
    }

    fn from_adapter(&self, http: &Client, file: &str) -> Option<Vec<u8>> {
        if !file_key(file) {
            return None;
        }
        let info = self.call(http, "get_image", json!({"file":file})).ok()?;
        if info["status"] != "ok" || info["retcode"] != 0 {
            return None;
        }
        let data = &info["data"];
        if let Some(bytes) = data["base64"]
            .as_str()
            .and_then(|v| inline(v, true))
            .or_else(|| inline(data["file"].as_str()?, false))
            .filter(|bytes| valid(bytes))
        {
            return Some(bytes);
        }
        if let Some(bytes) = self
            .media_dir
            .as_deref()
            .and_then(|root| shared(root, data["file"].as_str()?))
            .filter(|bytes| valid(bytes))
        {
            return Some(bytes);
        }
        let target = [data["url"].as_str(), data["file"].as_str()]
            .into_iter()
            .flatten()
            .filter_map(url)
            .find_map(|u| self.permitted_url(u))?;
        download(http, target).filter(|bytes| valid(bytes))
    }

    pub(super) fn image_bytes(
        &self,
        http: &Client,
        file: &str,
        link: Option<&str>,
    ) -> Option<Vec<u8>> {
        if let Some(bytes) = inline(file, false).filter(|bytes| valid(bytes)) {
            return Some(bytes);
        }
        let target = link.and_then(url).and_then(|u| self.permitted_url(u));
        // Keep support for explicitly configured media mirrors. Otherwise
        // ask the adapter first, then try the event's signed QQ image URL.
        if let Some(mirror) = target.as_ref().filter(|u| self.allowed(u)) {
            return download(http, mirror.clone())
                .filter(|bytes| valid(bytes))
                .or_else(|| self.from_adapter(http, file));
        }
        self.from_adapter(http, file)
            .or_else(|| download(http, target.filter(qq_image)?).filter(|bytes| valid(bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restrict_image_hosts_paths_and_adapter_keys() {
        for raw in [
            "https://multimedia.nt.qq.com.cn/download?appid=1406&fileid=aa&rkey=bb",
            "https://gchat.qpic.cn/gchatpic_new/0/0-123/0",
            "https://c2cpicdw.qpic.cn/offpic_new/0/item",
        ] {
            assert!(url(raw).is_some_and(|u| qq_image(&u)));
        }
        for raw in [
            "https://multimedia.nt.qq.com.cn/download?other_key=1",
            "https://gchat.qpic.cn/profile",
            "https://gchat.qpic.cn.example.org/gchatpic_new/0",
            "https://x@gchat.qpic.cn/gchatpic_new/0",
            "https://gchat.qpic.cn:8080/gchatpic_new/0",
            "http://gchat.qpic.cn/gchatpic_new/0",
            "file:///tmp/untrusted",
            "http://127.0.0.1/gchatpic_new/0",
        ] {
            assert!(!url(raw).is_some_and(|u| qq_image(&u)));
        }
        for file in [
            "../other",
            "%2e%2e",
            "https://localhost/",
            "file:///a",
            "C:\\bad",
            "",
        ] {
            assert!(!file_key(file));
        }
        assert!(file_key("a0ce8422-3.image"));
    }
}
