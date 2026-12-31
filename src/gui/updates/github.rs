use anyhow::{ensure, Context, Result};
use reqwest::{redirect::Policy, Client, Proxy, StatusCode};
use semver::Version;
use serde::Deserialize;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const LATEST: &str = "https://api.github.com/repos/KiefBC/glosser/releases/latest";
const MAX_BYTES: usize = 256 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

impl Release {
    fn newer_than(&self, installed: &Version) -> Result<Option<Version>> {
        let tag = self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name);
        let mut version = Version::parse(tag)?;
        ensure!(
            !self.draft && !self.prerelease && version.pre.is_empty(),
            "Expected a published stable release"
        );
        // Build metadata must not change the label or trigger another alert.
        version.build = semver::BuildMetadata::EMPTY;
        Ok(version.cmp_precedence(installed).is_gt().then_some(version))
    }
}

async fn fetch(endpoint: &str, proxy: Option<&str>) -> Result<Release> {
    // Never reuse a Twitch session, its cookie jar or its authorization headers.
    let mut builder = Client::builder()
        .user_agent(crate::APP_NAME)
        .timeout(Duration::from_secs(10))
        .redirect(Policy::none());
    if let Some(proxy) = proxy.filter(|s| !s.is_empty()) {
        builder = builder.proxy(Proxy::all(proxy)?);
    }
    let mut response = builder
        .build()?
        .get(endpoint)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2026-03-10")
        .send()
        .await?;
    ensure!(response.status() == StatusCode::OK, "Release unavailable");
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(chunk.len() <= MAX_BYTES - body.len(), "Release too large");
        body.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&body)?)
}

pub(super) fn check(proxy: Option<&str>, cancel: &CancellationToken) -> Result<Option<Version>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(cancel.run_until_cancelled(fetch(LATEST, proxy)));
    runtime.shutdown_background();
    let release = result.context("Update check cancelled")??;
    release.newer_than(&Version::parse(env!("CARGO_PKG_VERSION"))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::{
        matchers::{header, method, path},
        Mock, MockServer, ResponseTemplate,
    };

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
        }
    }

    #[test]
    fn only_newer_stable_versions_are_offered() {
        let current = Version::parse("1.9.3+local").unwrap();
        for tag in ["v1.9.3", "1.9.3+other", "v1.8.12"] {
            assert_eq!(release(tag).newer_than(&current).unwrap(), None);
        }
        for tag in ["v1.10.0", "1.10.0+build"] {
            assert_eq!(
                release(tag).newer_than(&current).unwrap(),
                Some(Version::new(1, 10, 0))
            );
        }
        let candidate = Version::parse("2.0.0-rc.1").unwrap();
        assert!(release("v2.0.0").newer_than(&candidate).unwrap().is_some());
    }

    #[test]
    fn invalid_tags_drafts_and_previews_are_not_stable_releases() {
        for release in [
            release("v1.3.0-rc.2"),
            release("v2.0"),
            release("v1.3.0/other"),
            Release {
                draft: true,
                ..release("v2.0.0")
            },
            Release {
                prerelease: true,
                ..release("v2.0.0")
            },
        ] {
            assert!(release.newer_than(&Version::new(1, 2, 0)).is_err());
        }
    }

    #[tokio::test]
    async fn requests_public_release_metadata_without_session_headers() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/latest"))
            .and(header("user-agent", crate::APP_NAME))
            .and(header("accept", "application/vnd.github+json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "tag_name":"v1.3.0", "draft":false, "prerelease":false,
                "html_url":"https://example.org/untrusted"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let release = fetch(&format!("{}/latest", server.uri()), None)
            .await
            .unwrap();
        assert_eq!(release.tag_name, "v1.3.0");
        let requests = server.received_requests().await.unwrap();
        for name in ["authorization", "cookie", "client-id"] {
            assert!(!requests[0].headers.contains_key(name));
        }
    }

    #[tokio::test]
    async fn rejects_redirects_rate_limits_and_unusable_responses() {
        let server = MockServer::start().await;
        let large = format!(
            r#"{{"tag_name":"v2.0.0","draft":false,"prerelease":false,"body":"{}"}}"#,
            "a".repeat(MAX_BYTES)
        );
        let responses = [
            ResponseTemplate::new(302).insert_header("Location", "/unexpected"),
            ResponseTemplate::new(403),
            ResponseTemplate::new(429),
            ResponseTemplate::new(200).set_body_string("not JSON"),
            ResponseTemplate::new(200).set_body_string(large),
        ];
        let count = responses.len();
        for (index, response) in responses.into_iter().enumerate() {
            let route = format!("/{index}");
            Mock::given(path(&route))
                .respond_with(response)
                .mount(&server)
                .await;
            assert!(fetch(&format!("{}{route}", server.uri()), None)
                .await
                .is_err());
        }
        assert_eq!(server.received_requests().await.unwrap().len(), count);
    }
}
