// SPDX-License-Identifier: GPL-3.0-or-later
//! Phone audio on the PC (Milestone 4.2): the `PhoneAudio` switch, the
//! capture session on the shell helper and `PhoneAudioState`.
//!
//! The capture runs while the switch is on, the helper is ready and **no
//! call exists**: the OUTPUT source takes everything the phone plays (and
//! silences the phone), which would fight the Bluetooth call path, so the
//! capture is stopped for the duration of a call and started again after.

use std::sync::Arc;
use std::time::Duration;

use tether_i18n::{gettext, gettext_f};
use tether_proto::v1::{self as pb};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

use super::{device_props_changed, lock, DeviceState, Features};
use crate::phone_audio::{self, Playback};
use crate::shell::Helper;

/// Automatic restarts after a failure before staying in `error`.
const MAX_FAILURES: u32 = 3;
/// Delay before such a restart.
const RETRY_DELAY: Duration = Duration::from_secs(3);

struct Session {
    id: String,
    cancel: CancellationToken,
    helper: Arc<Helper>,
}

/// Phone audio state of one device.
#[derive(Default)]
pub struct PhoneAudioState {
    /// `PhoneAudioState` (`None` before the first refresh).
    pub state: Option<&'static str>,
    /// `PhoneAudioDetail`.
    pub detail: String,
    session: Option<Session>,
    gen: u64,
    failures: u32,
}

/// What should be happening, from plain inputs.
#[derive(Debug, PartialEq, Eq)]
enum Want {
    /// Not capturing, with the state and detail to show.
    Stop(&'static str, String),
    /// Capturing from this source.
    Run(pb::AudioSource),
}

fn want(
    supported: bool,
    switched_on: bool,
    helper_abilities: Option<&[String]>,
    configured_source: &str,
    in_call: bool,
) -> Want {
    if !supported {
        return Want::Stop("unsupported", phone_audio::unsupported_detail());
    }
    if !switched_on {
        return Want::Stop("off", String::new());
    }
    let Some(abilities) = helper_abilities else {
        return Want::Stop(
            "off",
            gettext("Waiting for the enhanced tier (the phone's helper is not running)"),
        );
    };
    match phone_audio::choose_source(configured_source, abilities) {
        Err(detail) => Want::Stop("unsupported", detail),
        Ok(_) if in_call => Want::Stop("off", gettext("Paused while a call is in progress")),
        Ok(source) => Want::Run(source),
    }
}

/// [`Features::phone_audio_refresh`] behind a named future type: the refresh
/// schedules its own retries, which an `async fn` cannot express directly.
fn refresh_boxed(
    features: Arc<Features>,
    dev: Arc<DeviceState>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move { features.phone_audio_refresh(&dev).await })
}

impl Features {
    /// `PhoneAudio`.
    pub fn phone_audio_enabled(&self, id: &str) -> bool {
        self.ctx.config.get().device(id).phone_audio
    }

    /// `PhoneAudioState` and `PhoneAudioDetail`.
    pub fn phone_audio_published(&self, id: &str) -> (&'static str, String) {
        if let Some(dev) = self.device_if_open(id) {
            let st = lock(&dev.phone_audio);
            if let Some(state) = st.state {
                return (state, st.detail.clone());
            }
        }
        if phone_audio::SUPPORTED {
            ("off", String::new())
        } else {
            ("unsupported", phone_audio::unsupported_detail())
        }
    }

    /// Set `PhoneAudio` (persisted per device) and act on it.
    pub async fn set_phone_audio(self: &Arc<Self>, dev: &Arc<DeviceState>, on: bool) {
        let id = dev.id.clone();
        self.ctx
            .config
            .update(|c| c.devices.entry(id).or_default().phone_audio = on);
        info!(
            "phone audio of {} switched {}",
            &dev.id[..8],
            if on { "on" } else { "off" }
        );
        self.phone_audio_reset(dev);
        self.phone_audio_refresh(dev).await;
    }

    /// Forget earlier failures (user action, new helper).
    pub fn phone_audio_reset(&self, dev: &DeviceState) {
        lock(&dev.phone_audio).failures = 0;
    }

    async fn phone_audio_publish(&self, dev: &Arc<DeviceState>, state: &'static str, detail: &str) {
        let (state_changed, detail_changed) = {
            let mut st = lock(&dev.phone_audio);
            let s = st.state != Some(state);
            let d = st.detail != detail;
            st.state = Some(state);
            st.detail = detail.to_string();
            (s, d)
        };
        if state_changed {
            info!(
                "PhoneAudioState of {} = {state}{}",
                &dev.id[..8],
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(" ({detail})")
                }
            );
            device_props_changed!(self, &dev.id, phone_audio_state_changed);
        }
        if detail_changed {
            device_props_changed!(self, &dev.id, phone_audio_detail_changed);
        }
    }

    fn phone_audio_stop_session(&self, dev: &DeviceState) {
        let session = lock(&dev.phone_audio).session.take();
        if let Some(s) = session {
            debug!("stopping phone audio capture {} of {}", s.id, &dev.id[..8]);
            s.cancel.cancel();
            s.helper.stop_audio(&s.id);
        }
    }

    /// Start or stop the capture according to the switch, the helper and
    /// the call state, and publish `PhoneAudioState`.
    pub async fn phone_audio_refresh(self: &Arc<Self>, dev: &Arc<DeviceState>) {
        let _g = dev.phone_audio_lock.lock().await;
        let cfg = self.ctx.config.get();
        let helper = self.enhance_helper(dev).ok();
        let abilities = helper.as_ref().and_then(|h| h.hello()).map(|h| h.abilities);
        let in_call = !lock(&dev.calls).calls.is_empty();
        let source = match want(
            phone_audio::SUPPORTED,
            cfg.device(&dev.id).phone_audio,
            abilities.as_deref(),
            &cfg.phone_audio_source,
            in_call,
        ) {
            Want::Stop(state, detail) => {
                self.phone_audio_stop_session(dev);
                self.phone_audio_publish(dev, state, &detail).await;
                return;
            }
            Want::Run(source) => source,
        };
        let Some(helper) = helper else {
            return;
        };
        {
            let st = lock(&dev.phone_audio);
            // Already capturing on this helper.
            if st
                .session
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(&s.helper, &helper))
            {
                return;
            }
            // Gave up; a toggle or a new helper tries again.
            if st.failures >= MAX_FAILURES {
                return;
            }
        }
        // A session on a helper that was replaced.
        self.phone_audio_stop_session(dev);
        self.phone_audio_publish(dev, "starting", "").await;
        let (id, stream) = match helper.start_audio(source, 0).await {
            Ok(v) => v,
            Err(e) => {
                drop(_g);
                let detail = gettext_f(
                    "The phone could not start the capture: {error}",
                    &[("error", &e)],
                );
                self.phone_audio_failed(dev, &detail).await;
                return;
            }
        };
        let cancel = CancellationToken::new();
        let gen = {
            let mut st = lock(&dev.phone_audio);
            st.gen += 1;
            st.session = Some(Session {
                id: id.clone(),
                cancel: cancel.clone(),
                helper,
            });
            st.gen
        };
        let name = format!(
            "Tetheron: {}",
            self.ctx
                .core
                .device(&dev.id)
                .map(|d| d.name)
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| "phone".to_string())
        );
        debug!("phone audio capture {id} of {} started", &dev.id[..8]);
        let me = self.clone();
        let dev = dev.clone();
        tokio::spawn(async move {
            let (playing_tx, playing_rx) = tokio::sync::oneshot::channel::<i32>();
            let announce = {
                let me = me.clone();
                let dev = dev.clone();
                async move {
                    if let Ok(source) = playing_rx.await {
                        let current = lock(&dev.phone_audio).gen == gen
                            && lock(&dev.phone_audio).session.is_some();
                        if current {
                            me.phone_audio_publish(
                                &dev,
                                "playing",
                                phone_audio::source_name(source),
                            )
                            .await;
                        }
                    }
                }
            };
            tokio::spawn(announce);
            let result = tokio::select! {
                _ = cancel.cancelled() => return,
                r = phone_audio::play(
                    stream,
                    move |meta| Playback::open(&name, &meta),
                    move |meta| {
                        let _ = playing_tx.send(meta.source);
                    },
                ) => r,
            };
            // Ended without being asked to.
            let ours = {
                let mut st = lock(&dev.phone_audio);
                if st.gen == gen && st.session.is_some() {
                    st.session.take()
                } else {
                    None
                }
            };
            if let Some(s) = ours {
                s.helper.stop_audio(&s.id);
                let detail = match result {
                    Ok(()) => gettext("The phone closed the audio stream"),
                    Err(e) => e,
                };
                me.phone_audio_failed(&dev, &detail).await;
            }
        });
    }

    /// Show `error`, and try again a few times.
    async fn phone_audio_failed(self: &Arc<Self>, dev: &Arc<DeviceState>, detail: &str) {
        let retry = {
            let mut st = lock(&dev.phone_audio);
            st.failures += 1;
            st.failures < MAX_FAILURES
        };
        self.phone_audio_publish(dev, "error", detail).await;
        if retry {
            let me = self.clone();
            let dev = dev.clone();
            tokio::spawn(async move {
                tokio::time::sleep(RETRY_DELAY).await;
                refresh_boxed(me, dev).await;
            });
        }
    }

    /// `AudioEnded` from the helper (or the helper went away).
    pub async fn phone_audio_on_ended(
        self: &Arc<Self>,
        dev: &Arc<DeviceState>,
        id: &str,
        reason: &str,
    ) {
        let ours = {
            let mut st = lock(&dev.phone_audio);
            if st.session.as_ref().is_some_and(|s| s.id == id) {
                st.session.take()
            } else {
                None
            }
        };
        let Some(session) = ours else {
            return;
        };
        info!(
            "phone audio capture {id} of {} ended ({reason})",
            &dev.id[..8]
        );
        session.cancel.cancel();
        if reason == "helper_exited" {
            // The helper's restart brings the capture back.
            refresh_boxed(self.clone(), dev.clone()).await;
        } else {
            // Translators: {reason} is a short code from the phone, such as capture_error.
            let detail = gettext_f(
                "The phone stopped the capture ({reason})",
                &[("reason", &reason)],
            );
            self.phone_audio_failed(dev, &detail).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abilities(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn capture_decision() {
        let all = abilities(&["mirror.main", "audio.output", "audio.playback"]);
        // A build without GStreamer says so whatever the switch says.
        assert!(matches!(
            want(false, true, Some(&all), "auto", false),
            Want::Stop("unsupported", _)
        ));
        assert!(matches!(
            want(false, false, None, "auto", false),
            Want::Stop("unsupported", _)
        ));
        assert_eq!(
            want(true, false, Some(&all), "auto", false),
            Want::Stop("off", String::new())
        );
        // Requested, helper away: off with a reason; it starts when the helper is ready.
        assert!(
            matches!(want(true, true, None, "auto", false), Want::Stop("off", d) if !d.is_empty())
        );
        assert_eq!(
            want(true, true, Some(&all), "auto", false),
            Want::Run(pb::AudioSource::Output)
        );
        assert_eq!(
            want(true, true, Some(&all), "playback", false),
            Want::Run(pb::AudioSource::Playback)
        );
        // No capture while a call exists.
        assert!(
            matches!(want(true, true, Some(&all), "auto", true), Want::Stop("off", d) if d.contains("call"))
        );
        // The phone cannot capture, or not from the configured source.
        assert!(matches!(
            want(
                true,
                true,
                Some(&abilities(&["mirror.main"])),
                "auto",
                false
            ),
            Want::Stop("unsupported", _)
        ));
        assert!(matches!(
            want(true, true, Some(&all), "playback_dup", false),
            Want::Stop("unsupported", _)
        ));
    }
}
