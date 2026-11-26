use std::sync::Arc;

use futures_util::StreamExt;
use livekit::{
    prelude::RemoteVideoTrack,
    webrtc::{
        video_frame::{BoxVideoFrame, VideoFormatType, VideoRotation},
        video_stream::native::{NativeVideoStream, NativeVideoStreamOptions},
    },
};
use tokio::{sync::watch, task::JoinHandle};

const MAX_EDGE: u32 = 8_192;
const MAX_PIXELS: u32 = 4_096 * 2_160;

pub(crate) struct VideoFrame {
    pub(crate) revision: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

pub(crate) struct RemoteVideo {
    latest: watch::Receiver<Option<Arc<VideoFrame>>>,
    worker: JoinHandle<()>,
}

impl RemoteVideo {
    pub(crate) fn frame(&self) -> Option<Arc<VideoFrame>> {
        self.latest.borrow().clone()
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
}

impl Drop for RemoteVideo {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

pub(crate) fn spawn(track: RemoteVideoTrack, repaint: impl Fn() + Send + 'static) -> RemoteVideo {
    let (update, latest) = watch::channel(None);
    let worker = tokio::spawn(async move {
        let mut input = NativeVideoStream::with_options(
            track.rtc_track(),
            NativeVideoStreamOptions {
                queue_size_frames: Some(1),
            },
        );
        let mut revision = 1;
        while let Some(frame) = input.next().await {
            if let Some(frame) = rgba_frame(frame, revision) {
                if update.send(Some(Arc::new(frame))).is_err() {
                    return;
                }
                repaint();
                revision += 1;
            }
            tokio::task::yield_now().await;
        }
        if update.send(None).is_ok() {
            repaint();
        }
    });
    RemoteVideo { latest, worker }
}

fn rgba_frame(frame: BoxVideoFrame, revision: u64) -> Option<VideoFrame> {
    let width = frame.buffer.width();
    let height = frame.buffer.height();
    let pixels = width.checked_mul(height)?;
    if pixels == 0 || width > MAX_EDGE || height > MAX_EDGE || pixels > MAX_PIXELS {
        return None;
    }

    let mut rgba = vec![0; pixels as usize * 4];
    // Libyuv uses 32-bit register order. ABGR is RGBA bytes on little-endian Windows.
    frame.buffer.to_argb(
        VideoFormatType::ABGR,
        &mut rgba,
        width * 4,
        width as i32,
        height as i32,
    );

    let (width, height, rgba) = rotate(width, height, rgba, frame.rotation);
    Some(VideoFrame {
        revision,
        width,
        height,
        rgba,
    })
}

fn rotate(width: u32, height: u32, rgba: Vec<u8>, rotation: VideoRotation) -> (u32, u32, Vec<u8>) {
    use VideoRotation::*;
    if rotation == VideoRotation0 {
        return (width, height, rgba);
    }
    let (target_width, target_height) = match rotation {
        VideoRotation0 | VideoRotation180 => (width, height),
        VideoRotation90 | VideoRotation270 => (height, width),
    };
    let mut rotated = vec![0; rgba.len()];
    for y in 0..height {
        for x in 0..width {
            let (tx, ty) = match rotation {
                VideoRotation0 => (x, y),
                VideoRotation90 => (height - 1 - y, x),
                VideoRotation180 => (width - 1 - x, height - 1 - y),
                VideoRotation270 => (y, width - 1 - x),
            };
            let from = ((y * width + x) * 4) as usize;
            let to = ((ty * target_width + tx) * 4) as usize;
            rotated[to..to + 4].copy_from_slice(&rgba[from..from + 4]);
        }
    }
    (target_width, target_height, rotated)
}

#[cfg(test)]
mod tests {
    use livekit::webrtc::video_frame::{I420Buffer, VideoFrame};

    use super::*;

    #[test]
    fn decoded_red_frame_is_rgba_and_respects_rotation() {
        let mut buffer = I420Buffer::new(2, 4);
        let (y, u, v) = buffer.data_mut();
        y[..4].fill(82);
        y[4..].fill(35);
        u.fill(90);
        v.fill(240);
        let decoded = rgba_frame(
            VideoFrame::new(VideoRotation::VideoRotation90, Box::new(buffer)),
            14,
        )
        .expect("decode 2x4 fixture");
        assert_eq!(
            (decoded.width, decoded.height, decoded.revision),
            (4, 2, 14)
        );
        let dark = &decoded.rgba[..4];
        let bright = &decoded.rgba[8..12];
        assert!(dark[0] < 220);
        assert!(bright[0] >= 250);
        assert!(bright[1] <= 5 && bright[2] <= 5);
        assert_eq!(bright[3], 255);
        assert_eq!(&decoded.rgba[24..28], bright);
    }
}
