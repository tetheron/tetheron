// SPDX-License-Identifier: GPL-3.0-or-later
//! Update check (ADR-0023, phase 1): once a day the daemon asks GitHub for
//! the latest release and tells the user when it is newer than this build.
//! Nothing is downloaded or installed here.
//!
//! The request carries a `User-Agent` with our version and the stored
//! `ETag`, nothing about the user or the device. With `update_check` off no
//! request is made.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tracing::{debug, info, warn};

use super::{device_props_changed, lock, Features};

/// The latest published release; leaves out drafts and pre-releases.
const LATEST_URL: &str = "https://api.github.com/repos/tetheron/tetheron/releases/latest";

/// Release pages we are willing to show. A release's own `html_url` is used
/// only when it starts with this.
const RELEASES_PAGE: &str = "https://github.com/tetheron/tetheron/releases/";

const USER_AGENT: &str = concat!("Tetheron/", env!("CARGO_PKG_VERSION"));

/// This build.
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// After the daemon's start, before the first look at the schedule.
const FIRST_DELAY: Duration = Duration::from_secs(10 * 60);
/// How often the schedule is looked at.
const TICK: Duration = Duration::from_secs(60 * 60);
/// Between two checks that succeeded.
const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;
/// After a check that failed.
const RETRY_AFTER_SECS: u64 = 60 * 60;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY: u64 = 256 * 1024;

/// `major.minor.patch`, compared as numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64, u64, u64);

impl Version {
    /// Parses `0.7.0` or `v0.7.0`. A tag with anything after the numbers
    /// (`0.7.0-rc1`) is not a release we offer: `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.');
        let mut next = || -> Option<u64> {
            let part = parts.next()?;
            if part.is_empty() || part.len() > 9 || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let version = Version(next()?, next()?, next()?);
        parts.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// What `releases/latest` told us, as far as we use it.
#[derive(Debug, PartialEq, Eq)]
pub struct Release {
    /// The release's version, without a `v`.
    pub version: String,
    /// Its page on GitHub.
    pub url: String,
}

/// Reads the answer of `releases/latest`. `None` for a draft, a pre-release
/// or a tag that is not a plain version.
pub fn parse_release(body: &str) -> Option<Release> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    let flag = |name: &str| json.get(name).and_then(serde_json::Value::as_bool) == Some(true);
    if flag("draft") || flag("prerelease") {
        return None;
    }
    let version = Version::parse(json.get("tag_name")?.as_str()?)?;
    let url = json
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .filter(|u| u.starts_with(RELEASES_PAGE) && !u.chars().any(char::is_control))
        .map_or_else(|| format!("{RELEASES_PAGE}latest"), str::to_string);
    Some(Release {
        version: version.to_string(),
        url,
    })
}

/// What is kept between checks (`update.json` in the cache directory).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    /// `ETag` of the last answer, for `If-None-Match`.
    pub etag: String,
    /// Version of the latest release, or empty.
    pub latest: String,
    /// Its page.
    pub url: String,
    /// Unix seconds of the last check that succeeded.
    pub checked_at: u64,
    /// Unix seconds of the last check that failed since then.
    pub failed_at: u64,
    /// The version the user was last notified about.
    pub notified: String,
}

impl UpdateState {
    fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, path: &Path) {
        let write = || -> anyhow::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
            std::fs::rename(&tmp, path)?;
            Ok(())
        };
        if let Err(e) = write() {
            warn!("cannot write {}: {e:#}", path.display());
        }
    }

    /// Whether the schedule asks for a check at `now`.
    pub fn due(&self, now: u64) -> bool {
        let since = |then: u64| now.saturating_sub(then);
        if self.failed_at > self.checked_at {
            return since(self.failed_at) >= RETRY_AFTER_SECS;
        }
        self.checked_at == 0 || since(self.checked_at) >= CHECK_EVERY_SECS
    }

    /// The latest release if it is newer than `current`.
    pub fn newer_than(&self, current: &str) -> Option<(&str, &str)> {
        let latest = Version::parse(&self.latest)?;
        let current = Version::parse(current)?;
        (latest > current).then_some((self.latest.as_str(), self.url.as_str()))
    }
}

/// How this daemon was installed: decides what an update can do (ADR-0023).
pub fn install_kind() -> &'static str {
    if std::env::var_os("APPIMAGE").is_some_and(|v| !v.is_empty()) {
        return "appimage";
    }
    let Ok(exe) = std::env::current_exe() else {
        return "other";
    };
    install_kind_of(&exe, |list| std::fs::read_to_string(list).ok())
}

/// [`install_kind`] for an executable that is not an AppImage; `read` reads
/// a file as text.
fn install_kind_of(exe: &Path, read: impl Fn(&Path) -> Option<String>) -> &'static str {
    // The Debian package is called `tether`; dpkg lists the files it owns.
    let owned_by_dpkg = read(Path::new("/var/lib/dpkg/info/tether.list"))
        .is_some_and(|list| list.lines().any(|line| Path::new(line) == exe));
    if owned_by_dpkg {
        return "deb";
    }
    // The tarball's install script leaves its uninstaller next to us.
    let uninstaller = exe.with_file_name("tether-uninstall");
    if uninstaller.exists() {
        return "tarball";
    }
    "other"
}

/// The provider the rest of Tetheron uses (see `tether_core::tls`).
fn ring_provider() -> rustls::crypto::CryptoProvider {
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider()
}

enum Fetched {
    NotModified,
    Release { etag: String, body: String },
}

/// One request to GitHub. Blocking.
fn fetch(etag: &str) -> anyhow::Result<Fetched> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        // The system's certificate store.
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(ring_provider()))
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .user_agent(USER_AGENT)
        .build()
        .into();
    let mut request = agent
        .get(LATEST_URL)
        .header("Accept", "application/vnd.github+json");
    if !etag.is_empty() {
        request = request.header("If-None-Match", etag);
    }
    let mut response = request.call().context("asking GitHub")?;
    match response.status().as_u16() {
        304 => Ok(Fetched::NotModified),
        200 => {
            let etag = response
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            let body = response
                .body_mut()
                .with_config()
                .limit(MAX_BODY)
                .read_to_string()
                .context("reading GitHub's answer")?;
            Ok(Fetched::Release { etag, body })
        }
        status => bail!("GitHub answered {status}"),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The update check's state in [`Features`].
pub struct Updater {
    path: PathBuf,
    state: Mutex<UpdateState>,
    enabled: watch::Sender<bool>,
    /// One check at a time.
    checking: tokio::sync::Mutex<()>,
}

impl Updater {
    /// `cache_dir` is the daemon's cache directory; `enabled` the
    /// `update_check` setting.
    pub fn new(cache_dir: &Path, enabled: bool) -> Self {
        let path = cache_dir.join("update.json");
        Self {
            state: Mutex::new(UpdateState::load(&path)),
            path,
            enabled: watch::channel(enabled).0,
            checking: tokio::sync::Mutex::new(()),
        }
    }
}

impl Features {
    /// Follows the schedule while `UpdateCheck` is on.
    pub fn spawn_update_check(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut enabled = me.update.enabled.subscribe();
            tokio::time::sleep(FIRST_DELAY).await;
            loop {
                let on = *enabled.borrow_and_update();
                if on && lock(&me.update.state).due(now_secs()) {
                    if let Err(e) = me.update_check_now().await {
                        debug!("update check: {e:#}");
                    }
                }
                tokio::select! {
                    () = tokio::time::sleep(TICK) => {}
                    r = enabled.changed() => if r.is_err() { return },
                }
            }
        });
    }

    /// `UpdateCheck` was switched.
    pub fn update_set_enabled(&self, on: bool) {
        self.update.enabled.send_replace(on);
        // Called from the property's setter, which holds the interface:
        // the change signals have to wait until it has returned.
        let me = self.clone_arc();
        tokio::spawn(async move { me.update_props_changed().await });
    }

    /// `(version, release page)` of a release newer than this build; empty
    /// strings when there is none or the check is off.
    pub fn update_available(&self) -> (String, String) {
        if !self.ctx.config.get().update_check {
            return (String::new(), String::new());
        }
        lock(&self.update.state)
            .newer_than(CURRENT)
            .map(|(v, u)| (v.to_string(), u.to_string()))
            .unwrap_or_default()
    }

    /// Unix seconds of the last check that succeeded, 0 = never.
    pub fn update_checked_at(&self) -> u64 {
        lock(&self.update.state).checked_at
    }

    /// Whether `app_version` (a phone's `Hello.app_version`) is older than
    /// the latest release we know.
    pub fn update_for_app(&self, app_version: &str) -> bool {
        self.ctx.config.get().update_check
            && lock(&self.update.state).newer_than(app_version).is_some()
    }

    /// Asks GitHub now. Returns the newer version, or "" when this build is
    /// the latest.
    pub async fn update_check_now(&self) -> anyhow::Result<String> {
        if !self.ctx.config.get().update_check {
            bail!("the update check is switched off");
        }
        let _one = self.update.checking.lock().await;
        let etag = {
            let st = lock(&self.update.state);
            // Without a stored result a 304 would tell us nothing.
            if st.latest.is_empty() {
                String::new()
            } else {
                st.etag.clone()
            }
        };
        let fetched = tokio::task::spawn_blocking(move || fetch(&etag))
            .await
            .map_err(|e| anyhow!("update check task: {e}"))?;
        let now = now_secs();
        let result = fetched.and_then(|fetched| match fetched {
            Fetched::NotModified => Ok(None),
            Fetched::Release { etag, body } => parse_release(&body)
                .map(|release| Some((etag, release)))
                .ok_or_else(|| anyhow!("GitHub's answer names no release we understand")),
        });
        let notify = {
            let mut st = lock(&self.update.state);
            match &result {
                Ok(new) => {
                    if let Some((etag, release)) = new {
                        st.etag.clone_from(etag);
                        st.latest.clone_from(&release.version);
                        st.url.clone_from(&release.url);
                    }
                    st.checked_at = now;
                    st.failed_at = 0;
                }
                Err(_) => st.failed_at = now,
            }
            let notify = match st.newer_than(CURRENT) {
                Some((version, url)) if result.is_ok() && st.notified != version => {
                    Some((version.to_string(), url.to_string()))
                }
                _ => None,
            };
            if let Some((version, _)) = &notify {
                st.notified.clone_from(version);
            }
            st.save(&self.update.path);
            notify
        };
        result?;
        let (available, _) = self.update_available();
        if available.is_empty() {
            info!("update check: {CURRENT} is the latest release");
        } else {
            info!("update check: {available} is available (this is {CURRENT})");
        }
        if let (Some((version, url)), Some(mirror)) = (notify, &self.ctx.mirror) {
            mirror.post_update_available(&version, &url).await;
        }
        // `CheckForUpdates` holds the interface while it waits for us: the
        // change signals go out on their own.
        let me = self.clone_arc();
        tokio::spawn(async move { me.update_props_changed().await });
        Ok(available)
    }

    async fn update_props_changed(&self) {
        if let Some(iface) = self.daemon_iface().await {
            let g = iface.get().await;
            let em = iface.signal_emitter();
            let results = [
                g.update_available_changed(em).await,
                g.update_url_changed(em).await,
                g.update_checked_at_changed(em).await,
            ];
            for e in results.into_iter().filter_map(Result::err) {
                warn!("PropertiesChanged of the update check: {e}");
            }
        }
        for dev in self.ctx.core.devices() {
            if dev.connected {
                device_props_changed!(self, &dev.id, app_update_available_changed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_as_numbers() {
        let v = |s| Version::parse(s);
        assert_eq!(v("0.7.0"), Some(Version(0, 7, 0)));
        assert_eq!(v("v1.2.3"), v("1.2.3"));
        assert_eq!(v(" 0.6.0\n"), Some(Version(0, 6, 0)));
        assert!(v("0.10.0") > v("0.9.0"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("0.6.1") > v("0.6.0"));
    }

    #[test]
    fn tags_that_are_not_plain_versions_are_refused() {
        for bad in [
            "",
            "0.7",
            "0.7.0.1",
            "0.7.0-rc1",
            "0.7.0+build",
            "v",
            "latest",
            "0.-1.0",
            "0.+7.0",
            "1..0",
            "0.7.x",
            "99999999999.0.0",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_release_is_read_from_githubs_answer() {
        let body = r#"{"tag_name":"v0.7.0","draft":false,"prerelease":false,
            "html_url":"https://github.com/tetheron/tetheron/releases/tag/v0.7.0","assets":[]}"#;
        assert_eq!(
            parse_release(body),
            Some(Release {
                version: "0.7.0".into(),
                url: "https://github.com/tetheron/tetheron/releases/tag/v0.7.0".into(),
            })
        );
    }

    #[test]
    fn drafts_prereleases_and_odd_answers_are_not_offered() {
        assert_eq!(
            parse_release(r#"{"tag_name":"v0.7.0","prerelease":true}"#),
            None
        );
        assert_eq!(parse_release(r#"{"tag_name":"v0.7.0","draft":true}"#), None);
        assert_eq!(parse_release(r#"{"tag_name":"v0.7.0-rc1"}"#), None);
        assert_eq!(parse_release(r#"{"message":"Not Found"}"#), None);
        assert_eq!(parse_release("<html>"), None);
    }

    #[test]
    fn a_page_elsewhere_is_replaced_by_the_releases_page() {
        for url in [
            r#""https://example.org/evil""#,
            r#""https://github.com/tetheron/other/releases/tag/v0.7.0""#,
            r#""javascript:alert(1)""#,
            "null",
        ] {
            let body = format!(r#"{{"tag_name":"0.7.0","html_url":{url}}}"#);
            assert_eq!(
                parse_release(&body).map(|r| r.url),
                Some("https://github.com/tetheron/tetheron/releases/latest".into()),
                "{url}"
            );
        }
    }

    #[test]
    fn the_schedule_is_a_day_after_success_and_an_hour_after_failure() {
        let mut st = UpdateState::default();
        assert!(st.due(1_000_000), "never checked");
        st.checked_at = 1_000_000;
        assert!(!st.due(1_000_000 + CHECK_EVERY_SECS - 1));
        assert!(st.due(1_000_000 + CHECK_EVERY_SECS));
        // A failure after the day has passed: wait an hour, not a day.
        st.failed_at = 1_000_000 + CHECK_EVERY_SECS;
        assert!(!st.due(st.failed_at + RETRY_AFTER_SECS - 1));
        assert!(st.due(st.failed_at + RETRY_AFTER_SECS));
        // A clock set back does not check at once.
        st.failed_at = 0;
        assert!(!st.due(500));
    }

    #[test]
    fn only_a_newer_release_is_an_update() {
        let st = UpdateState {
            latest: "0.7.0".into(),
            url: "https://github.com/tetheron/tetheron/releases/tag/v0.7.0".into(),
            ..Default::default()
        };
        assert_eq!(st.newer_than("0.6.0").map(|(v, _)| v), Some("0.7.0"));
        assert_eq!(st.newer_than("0.7.0"), None);
        assert_eq!(st.newer_than("0.8.0"), None, "a build ahead of the release");
        assert_eq!(st.newer_than(""), None, "a phone that told no version");
        assert_eq!(UpdateState::default().newer_than("0.6.0"), None);
    }

    #[test]
    fn the_state_survives_a_round_trip_and_a_broken_file() {
        let dir = std::env::temp_dir().join(format!("tetherd-update-{}", uuid::Uuid::new_v4()));
        let path = dir.join("update.json");
        let st = UpdateState {
            etag: "W/\"abc\"".into(),
            latest: "0.7.0".into(),
            url: "https://github.com/tetheron/tetheron/releases/tag/v0.7.0".into(),
            checked_at: 42,
            failed_at: 0,
            notified: "0.7.0".into(),
        };
        st.save(&path);
        assert_eq!(UpdateState::load(&path), st);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(UpdateState::load(&path), UpdateState::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_kind_of_installation_is_told_from_the_files_around_us() {
        let none = |_: &Path| None;
        assert_eq!(
            install_kind_of(Path::new("/usr/bin/tetherd"), none),
            "other"
        );
        let dpkg = |_: &Path| Some("/usr/bin/tether\n/usr/bin/tetherd\n".to_string());
        assert_eq!(install_kind_of(Path::new("/usr/bin/tetherd"), dpkg), "deb");
        // A build of our own next to an installed package.
        assert_eq!(install_kind_of(Path::new("/home/u/tetherd"), dpkg), "other");
        let dir = std::env::temp_dir().join(format!("tetherd-kind-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tether-uninstall"), "").unwrap();
        assert_eq!(install_kind_of(&dir.join("tetherd"), none), "tarball");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
