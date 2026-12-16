//! Public documentation for the exact release displayed in the local market.
//! Browser requests never contain a repository, hostname, commit or file path.
use super::*;
use std::collections::VecDeque;
use std::io::Read;
use std::time::{Duration, Instant};

const MAX_BYTES: usize = 160 * 1024;
const MAX_ENTRIES: usize = 24;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Section {
    Readme,
    Changelog,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::web::plugins) struct Request {
    key: String,
    version_token: String,
    section: Section,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Source {
    repository: String,
    commit: String,
    section: Section,
}

#[derive(Clone)]
struct Page {
    text: String,
    link: String,
}

#[derive(Default)]
pub(in crate::web::plugins) struct Cache(Mutex<VecDeque<(Source, Option<Page>)>>);

impl Cache {
    fn lookup(
        &self,
        source: &Source,
        load: impl FnOnce() -> Result<Option<Page>, HostError>,
    ) -> Result<Option<Page>, HostError> {
        if let Some(page) = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(k, _)| k == source)
            .map(|(_, page)| page.clone())
        {
            return Ok(page);
        }
        let page = load()?;
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(key, _)| key != source);
        while entries.len() >= MAX_ENTRIES {
            entries.pop_front();
        }
        entries.push_back((source.clone(), page.clone()));
        Ok(page)
    }
}

fn unavailable() -> HostError {
    HostError::Bad("插件文档暂不可用。")
}

impl Source {
    fn checked(repository: &str, commit: &str, section: Section) -> Result<Self, HostError> {
        let repository = catalog::repository(repository).map_err(|_| HostError::NotFound)?;
        if !catalog::is_sha(commit) {
            return Err(HostError::NotFound);
        }
        Ok(Self {
            repository,
            commit: commit.into(),
            section,
        })
    }

    fn from_listing(row: &Listing, section: Section) -> Result<Self, HostError> {
        if row.source != MAI {
            return Err(HostError::NotFound);
        }
        if let Some(proof) = row
            .installed
            .as_ref()
            .and_then(|i| i.package().upstream.as_ref())
        {
            return Self::checked(&proof.repository, &proof.commit, section);
        }
        let entry = row.remote.as_ref().ok_or(HostError::NotFound)?;
        Self::checked(&entry.repository, &entry.commit, section)
    }

    fn lookup(
        &self,
        mut read: impl FnMut(&str) -> Result<Option<Vec<u8>>, HostError>,
    ) -> Result<Option<Page>, HostError> {
        let path = self
            .repository
            .strip_prefix("https://github.com/")
            .ok_or(HostError::NotFound)?;
        let names = match self.section {
            Section::Readme => ["README.md", "README.zh-CN.md", "readme.md"],
            Section::Changelog => ["CHANGELOG.md", "Changelog.md", "changelog.md"],
        };
        for file in names {
            let url = format!(
                "https://raw.githubusercontent.com/{path}/{}/{file}",
                self.commit
            );
            let Some(data) = read(&url)? else { continue };
            if data.len() > MAX_BYTES || data.contains(&0) {
                return Err(unavailable());
            }
            let text = String::from_utf8(data).map_err(|_| unavailable())?;
            if !text.trim().is_empty() {
                return Ok(Some(Page {
                    text,
                    link: format!("{}/blob/{}/{file}", self.repository, self.commit),
                }));
            }
        }
        Ok(None)
    }

    fn fetch(&self) -> Result<Option<Page>, HostError> {
        let end = Instant::now() + Duration::from_secs(8);
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .no_proxy()
            .referer(false)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(4))
            .user_agent(concat!("Aionema/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| unavailable())?;
        self.lookup(|url| {
            let remaining = end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(unavailable());
            }
            let response = client
                .get(url)
                .header("Accept-Encoding", "identity")
                .timeout(remaining)
                .send()
                .map_err(|_| unavailable())?;
            if response.status() == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if response.status() != StatusCode::OK
                || response
                    .content_length()
                    .is_some_and(|n| n > MAX_BYTES as u64)
            {
                return Err(unavailable());
            }
            let mut data = Vec::new();
            response
                .take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|_| unavailable())?;
            Ok(Some(data))
        })
    }
}

pub(in crate::web::plugins) async fn read(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Query(query): Query<Request>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let resolve = || {
            owner(&app, &who, |c, _, life| {
                let row = Market::load(c, life)?.locate(life, &query.key, &query.version_token)?;
                Source::from_listing(&row, query.section)
            })
        };
        let source = resolve()?;
        // Never hold the deployment lock across a remote read.
        let page = app.plugins.docs.lookup(&source, || source.fetch())?;
        if resolve()? != source {
            return Err(StoreError::Stale.into());
        }
        Ok(Json(
            json!({"key":query.key,"version_token":query.version_token,"section":query.section,
            "content":page.as_ref().map(|p|&p.text),"source_url":page.as_ref().map(|p|&p.link)}),
        ))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_pinned_repository_can_supply_markdown_and_text_is_bounded() {
        let rev = "a".repeat(40);
        let repo = "https://github.com/example/sample";
        for bad in [
            "https://example.com/a/b",
            "https://github.com/example/../a",
            "https://github.com/a/%2e%2e",
            "https://github.com/a/b?raw=true",
        ] {
            assert!(Source::checked(bad, &rev, Section::Readme).is_err());
        }
        assert!(Source::checked(repo, "main", Section::Readme).is_err());
        let src = Source::checked(repo, &rev, Section::Readme).unwrap();
        let cache = Cache::default();
        let page = cache
            .lookup(&src, || {
                src.lookup(|url| {
                    assert!(url.starts_with(&format!(
                        "https://raw.githubusercontent.com/example/sample/{rev}/"
                    )));
                    Ok(url
                        .ends_with("README.zh-CN.md")
                        .then(|| "# 合成文档".as_bytes().to_vec()))
                })
            })
            .unwrap()
            .unwrap();
        assert_eq!(page.link, format!("{repo}/blob/{rev}/README.zh-CN.md"));
        assert_eq!(
            cache.lookup(&src, || unreachable!()).unwrap().unwrap().text,
            "# 合成文档"
        );
        for bad in [vec![0xff], vec![0], vec![1; MAX_BYTES + 1]] {
            assert!(src.lookup(|_| Ok(Some(bad.clone()))).is_err());
        }
        let log = Source::checked(repo, &rev, Section::Changelog).unwrap();
        assert!(
            cache
                .lookup(&log, || log.lookup(|url| {
                    assert!(!url.contains("README"));
                    Ok(None)
                }))
                .unwrap()
                .is_none()
        );
    }
}
