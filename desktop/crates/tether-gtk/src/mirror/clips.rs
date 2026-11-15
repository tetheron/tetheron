// SPDX-License-Identifier: GPL-3.0-or-later
//! Two tiny pre-encoded H.264 clips (constrained baseline, 30 fps, 90 frames,
//! key frame every 30, access-unit delimiters) for the mock phone and the
//! decode tests: a bouncing ball with a running clock, in portrait and in
//! landscape, so the rotation path can be exercised. Made with
//!
//! ```sh
//! gst-launch-1.0 videotestsrc num-buffers=90 pattern=ball motion=sweep \
//!   ! video/x-raw,width=360,height=800,framerate=30/1 ! timeoverlay ! videoconvert \
//!   ! x264enc tune=zerolatency bitrate=150 key-int-max=30 bframes=0 aud=true byte-stream=true \
//!   ! video/x-h264,profile=constrained-baseline ! filesink location=mirror-portrait.h264
//! ```

use tether_proto::v1::{MirrorMeta, VideoCodec};

use super::framing::{encode_meta, split_access_units, VideoPacket};

pub const PORTRAIT: &[u8] = include_bytes!("../../data/mock/mirror-portrait.h264");
pub const LANDSCAPE: &[u8] = include_bytes!("../../data/mock/mirror-landscape.h264");
pub const PORTRAIT_SIZE: (u32, u32) = (360, 800);
pub const LANDSCAPE_SIZE: (u32, u32) = (800, 360);
/// Microseconds between frames.
pub const FRAME_INTERVAL_US: u64 = 33_333;

/// The video records of one pass through a clip, the way the phone's helper
/// sends them: parameter sets as a codec-config packet, then one packet per
/// access unit. `pts_us` keeps counting across calls.
pub fn video_records(clip: &[u8], pts_us: &mut u64) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for unit in split_access_units(clip) {
        if !unit.config.is_empty() {
            out.push(
                VideoPacket {
                    pts_us: *pts_us,
                    config: true,
                    key: false,
                    data: unit.config,
                }
                .to_record(),
            );
        }
        out.push(
            VideoPacket {
                pts_us: *pts_us,
                config: false,
                key: unit.key,
                data: unit.frame,
            }
            .to_record(),
        );
        *pts_us += FRAME_INTERVAL_US;
    }
    out
}

pub fn meta(width: u32, height: u32) -> MirrorMeta {
    MirrorMeta {
        codec: VideoCodec::H264 as i32,
        width,
        height,
        rotation: u32::from(width > height),
        display_id: 0,
    }
}

/// `MirrorMeta` followed by one pass through the clip.
#[cfg(all(test, feature = "mirror"))]
pub fn stream_records(clip: &[u8], width: u32, height: u32, pts_us: &mut u64) -> Vec<Vec<u8>> {
    let mut out = vec![encode_meta(&meta(width, height))];
    out.extend(video_records(clip, pts_us));
    out
}

/// The kind-1 record announcing a stream of this size.
pub fn meta_record(width: u32, height: u32) -> Vec<u8> {
    encode_meta(&meta(width, height))
}
