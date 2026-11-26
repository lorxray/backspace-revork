use std::{
    ptr, slice,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc as thread_channel,
    },
    thread,
    time::{Duration, Instant},
};

use tokio::sync::mpsc;
use windows::{
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Media::MediaFoundation as mf,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
    },
    core::{Error as WindowsError, GUID, HRESULT, HSTRING, Interface, Ref, implement},
};

const MAX_EDGE: u32 = 1_920;
const MAX_PIXELS: u32 = 1_920 * 1_080;
const PREFERRED_PIXELS: u32 = 1_280 * 720;
const VIDEO_STREAM: u32 = mf::MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const FRAME_TIMEOUT: Duration = Duration::from_secs(5);

type Result<T> = std::result::Result<T, CameraError>;

#[derive(Debug, thiserror::Error)]
pub(crate) enum CameraError {
    #[error("Камера не поддерживает доступный формат изображения")]
    UnsupportedFormat,
    #[error("Камера вернула кадр с неподдерживаемым форматом или размером")]
    InvalidFrame,
    #[error("Камера перестала передавать изображение")]
    Stalled,
    #[error("Камера сообщила об ошибке захвата")]
    CaptureFailed,
    #[error("Не удалось запустить поток камеры: {0}")]
    Worker(#[from] std::io::Error),
    #[error("Не удалось открыть или прочитать камеру Windows: {0}")]
    Windows(#[from] WindowsError),
}

#[derive(Clone)]
pub(crate) struct CameraDevice {
    id: String,
    name: String,
}

impl CameraDevice {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Opens the selected camera on a worker. Call after an explicit user action.
    pub(crate) fn start(&self) -> Result<CameraCapture> {
        let device = self.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stopped);
        let (output, frames) = mpsc::channel(2);
        thread::Builder::new()
            .name("backspace-camera".into())
            .spawn(move || {
                if let Err(error) = capture(&device.id, &worker_stop, &output)
                    && !worker_stop.load(Ordering::Acquire)
                {
                    // The frame sender keeps one channel slot free for a terminal error.
                    let _ = output.try_send(Err(error));
                }
            })?;
        Ok(CameraCapture { stopped, frames })
    }
}

pub(crate) struct CameraFrame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bgra: Vec<u8>,
}

pub(crate) struct CameraCapture {
    stopped: Arc<AtomicBool>,
    frames: mpsc::Receiver<Result<CameraFrame>>,
}

impl CameraCapture {
    pub(crate) async fn next_frame(&mut self) -> Result<Option<CameraFrame>> {
        self.frames.recv().await.transpose()
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

/// Lists devices without activating their media sources. Call on a blocking worker.
pub(crate) fn cameras() -> Result<Vec<CameraDevice>> {
    let _platform = Platform::start()?;
    let attributes = video_device_attributes()?;
    let mut devices = DeviceList {
        data: ptr::null_mut(),
        len: 0,
    };
    // SAFETY: Media Foundation initializes the pointer/count and returns ownership of the array.
    unsafe { mf::MFEnumDeviceSources(&attributes, &mut devices.data, &mut devices.len) }?;
    let mut output = Vec::new();
    for source in devices.as_slice().iter().flatten() {
        if let Ok(id) = read_string(
            source,
            &mf::MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
        ) && !id.is_empty()
        {
            let name = read_string(source, &mf::MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
                .ok()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| format!("Камера {}", output.len() + 1));
            output.push(CameraDevice { id, name });
        }
    }
    Ok(output)
}

struct DeviceList {
    data: *mut Option<mf::IMFActivate>,
    len: u32,
}

impl DeviceList {
    fn as_slice(&self) -> &[Option<mf::IMFActivate>] {
        if self.data.is_null() {
            return &[];
        }
        // SAFETY: MFEnumDeviceSources allocated len initialized interface slots.
        unsafe { slice::from_raw_parts(self.data, self.len as usize) }
    }
}

impl Drop for DeviceList {
    fn drop(&mut self) {
        if !self.data.is_null() {
            // SAFETY: Release the owned interface references before freeing the COM array.
            unsafe {
                let slots = ptr::slice_from_raw_parts_mut(self.data, self.len as usize);
                ptr::drop_in_place(slots);
                CoTaskMemFree(Some(self.data.cast()));
            }
        }
    }
}

struct ComApartment(bool);

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: This thread owns one successful CoInitializeEx call.
            unsafe { CoUninitialize() };
        }
    }
}

struct Platform {
    _apartment: ComApartment,
}

impl Platform {
    fn start() -> Result<Self> {
        // SAFETY: Initialize COM for the current thread; no reserved pointer is passed.
        let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if initialized != RPC_E_CHANGED_MODE {
            initialized.ok()?;
        }
        let apartment = ComApartment(initialized.is_ok());
        // SAFETY: Startup is paired with shutdown on this COM thread.
        unsafe { mf::MFStartup(mf::MF_VERSION, mf::MFSTARTUP_FULL) }?;
        Ok(Self {
            _apartment: apartment,
        })
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        // SAFETY: This instance owns a successful startup. Its COM objects are already released.
        let _ = unsafe { mf::MFShutdown() };
    }
}

fn new_attributes(size: u32) -> Result<mf::IMFAttributes> {
    let mut attributes = None;
    // SAFETY: The writable out-parameter takes ownership of the created attributes.
    unsafe { mf::MFCreateAttributes(&mut attributes, size) }?;
    attributes.ok_or(CameraError::CaptureFailed)
}

fn video_device_attributes() -> Result<mf::IMFAttributes> {
    let attributes = new_attributes(2)?;
    // SAFETY: Both pointers address stable Media Foundation property GUIDs.
    unsafe {
        attributes.SetGUID(
            &mf::MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &mf::MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
    }
    Ok(attributes)
}

fn read_string(attributes: &mf::IMFAttributes, key: &GUID) -> Result<String> {
    // SAFETY: The getter uses a valid key and then copies into an owned size-checked buffer.
    unsafe {
        let len = attributes.GetStringLength(key)?;
        let mut buffer = vec![0; len as usize + 1];
        attributes.GetString(key, &mut buffer, None)?;
        Ok(String::from_utf16_lossy(&buffer[..len as usize]))
    }
}

struct MediaSource(mf::IMFMediaSource);

impl Drop for MediaSource {
    fn drop(&mut self) {
        // SAFETY: This object owns the camera source. The reader has already been released.
        let _ = unsafe { self.0.Shutdown() };
    }
}

#[derive(Clone, Copy)]
struct FrameFormat {
    width: u32,
    height: u32,
    stride: i32,
}

enum Sample {
    Frame(CameraFrame),
    FormatChanged,
    Empty,
    End,
}

#[implement(mf::IMFSourceReaderCallback)]
struct ReaderCallback {
    events: thread_channel::SyncSender<Result<Sample>>,
    format: Arc<Mutex<Option<FrameFormat>>>,
    stopped: Arc<AtomicBool>,
}

impl mf::IMFSourceReaderCallback_Impl for ReaderCallback_Impl {
    fn OnReadSample(
        &self,
        status: HRESULT,
        _stream: u32,
        flags: u32,
        _timestamp: i64,
        sample: Ref<mf::IMFSample>,
    ) -> windows::core::Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        let event = if let Err(error) = status.ok() {
            Err(error.into())
        } else if flags & mf::MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            Err(CameraError::CaptureFailed)
        } else if flags & mf::MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            Ok(Sample::End)
        } else if flags & mf::MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
            Ok(Sample::FormatChanged)
        } else if let Some(sample) = sample.as_ref() {
            self.format
                .lock()
                .ok()
                .and_then(|format| *format)
                .ok_or(CameraError::InvalidFrame)
                .and_then(|format| read_frame(sample, format).map(Sample::Frame))
        } else {
            Ok(Sample::Empty)
        };
        let _ = self.events.try_send(event);
        Ok(())
    }

    fn OnFlush(&self, _stream: u32) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnEvent(&self, _stream: u32, _event: Ref<mf::IMFMediaEvent>) -> windows::core::Result<()> {
        Ok(())
    }
}

fn capture(
    id: &str,
    stopped: &Arc<AtomicBool>,
    output: &mpsc::Sender<Result<CameraFrame>>,
) -> Result<()> {
    let _platform = Platform::start()?;
    let attributes = video_device_attributes()?;
    let id = HSTRING::from(id);
    if stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    // SAFETY: id is the concrete device's NUL-terminated Media Foundation symbolic link.
    let source = unsafe {
        attributes.SetString(
            &mf::MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
            &id,
        )?;
        MediaSource(mf::MFCreateDeviceSource(&attributes)?)
    };
    let format = Arc::new(Mutex::new(None));
    let (send_event, events) = thread_channel::sync_channel(1);
    let callback: mf::IMFSourceReaderCallback = ReaderCallback {
        events: send_event,
        format: Arc::clone(&format),
        stopped: Arc::clone(stopped),
    }
    .into();
    let attributes = new_attributes(2)?;
    // SAFETY: These valid COM objects remain alive through the source reader's teardown.
    let reader = unsafe {
        attributes.SetUnknown(&mf::MF_SOURCE_READER_ASYNC_CALLBACK, &callback)?;
        attributes.SetUINT32(&mf::MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = mf::MFCreateSourceReaderFromMediaSource(&source.0, &attributes)?;
        reader.SetStreamSelection(mf::MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(VIDEO_STREAM, true)?;
        reader
    };
    configure_format(&reader)?;
    let result = receive_frames(&reader, &format, &events, stopped, output);
    if stopped.load(Ordering::Acquire) {
        // SAFETY: Flush cancels the one outstanding async read on this live reader.
        let _ = unsafe { reader.Flush(VIDEO_STREAM) };
    }
    result
}

fn receive_frames(
    reader: &mf::IMFSourceReader,
    format: &Mutex<Option<FrameFormat>>,
    events: &thread_channel::Receiver<Result<Sample>>,
    stopped: &AtomicBool,
    output: &mpsc::Sender<Result<CameraFrame>>,
) -> Result<()> {
    let refresh_format = || {
        let frame = current_format(reader)?;
        *format.lock().map_err(|_| CameraError::CaptureFailed)? = Some(frame);
        Ok::<_, CameraError>(())
    };
    refresh_format()?;
    let mut last_frame = Instant::now();
    while !stopped.load(Ordering::Acquire) {
        // SAFETY: An async source reader requires null out-parameters. Exactly one read is pending.
        unsafe { reader.ReadSample(VIDEO_STREAM, 0, None, None, None, None) }?;
        let sample = loop {
            if stopped.load(Ordering::Acquire) {
                return Ok(());
            }
            match events.recv_timeout(POLL_INTERVAL) {
                Ok(event) => break event?,
                Err(thread_channel::RecvTimeoutError::Timeout)
                    if last_frame.elapsed() < FRAME_TIMEOUT => {}
                Err(_) => return Err(CameraError::Stalled),
            }
        };
        match sample {
            Sample::Frame(frame) => {
                last_frame = Instant::now();
                if output.capacity() > 1 {
                    let _ = output.try_send(Ok(frame));
                }
            }
            Sample::FormatChanged => refresh_format()?,
            Sample::Empty => {}
            Sample::End => return Ok(()),
        }
        if last_frame.elapsed() >= FRAME_TIMEOUT {
            return Err(CameraError::Stalled);
        }
    }
    Ok(())
}

fn valid_size(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= MAX_EDGE
        && height <= MAX_EDGE
        && width * height <= MAX_PIXELS
}

fn dimensions(media: &mf::IMFMediaType) -> Result<(u32, u32)> {
    // SAFETY: MF_MT_FRAME_SIZE stores two packed 32-bit dimensions on the media type.
    let size = unsafe { media.GetUINT64(&mf::MF_MT_FRAME_SIZE) }?;
    Ok(((size >> 32) as u32, size as u32))
}

fn configure_format(reader: &mf::IMFSourceReader) -> Result<()> {
    let mut supported = Vec::new();
    // SAFETY: The source reader and its media types are owned on this COM thread.
    unsafe {
        for index in 0.. {
            let media = match reader.GetNativeMediaType(VIDEO_STREAM, index) {
                Ok(media) => media,
                Err(error) if error.code() == mf::MF_E_NO_MORE_TYPES => break,
                Err(error) => return Err(error.into()),
            };
            let Ok((width, height)) = dimensions(&media) else {
                continue;
            };
            if !valid_size(width, height) {
                continue;
            }
            let area = width * height;
            let rate = media.GetUINT64(&mf::MF_MT_FRAME_RATE).unwrap_or_default();
            let fps = ((rate >> 32) as u32) / (rate as u32).max(1);
            let preference = (
                area <= PREFERRED_PIXELS,
                (15..=30).contains(&fps),
                area,
                fps.min(30),
            );
            supported.push((preference, width, height, media));
        }
        supported.sort_unstable_by_key(|(preference, ..)| std::cmp::Reverse(*preference));
        for (_, width, height, media) in supported {
            let rgb = mf::MFCreateMediaType()?;
            rgb.SetGUID(&mf::MF_MT_MAJOR_TYPE, &mf::MFMediaType_Video)?;
            rgb.SetGUID(&mf::MF_MT_SUBTYPE, &mf::MFVideoFormat_RGB32)?;
            rgb.SetUINT64(
                &mf::MF_MT_FRAME_SIZE,
                (u64::from(width) << 32) | u64::from(height),
            )?;
            if reader
                .SetCurrentMediaType(VIDEO_STREAM, None, &media)
                .is_ok()
                && reader.SetCurrentMediaType(VIDEO_STREAM, None, &rgb).is_ok()
            {
                return Ok(());
            }
        }
    }
    Err(CameraError::UnsupportedFormat)
}

fn current_format(reader: &mf::IMFSourceReader) -> Result<FrameFormat> {
    // SAFETY: The configured video stream has an active Media Foundation type.
    let current = unsafe { reader.GetCurrentMediaType(VIDEO_STREAM) }?;
    let (width, height) = dimensions(&current)?;
    // SAFETY: MF_MT_SUBTYPE and MF_MT_DEFAULT_STRIDE have known storage types.
    let (subtype, stride) = unsafe {
        (
            current.GetGUID(&mf::MF_MT_SUBTYPE)?,
            current
                .GetUINT32(&mf::MF_MT_DEFAULT_STRIDE)
                .map(|value| value as i32)
                .or_else(|_| {
                    mf::MFGetStrideForBitmapInfoHeader(mf::MFVideoFormat_RGB32.data1, width)
                })?,
        )
    };
    if !valid_size(width, height)
        || subtype != mf::MFVideoFormat_RGB32
        || stride.unsigned_abs() < width * 4
    {
        return Err(CameraError::InvalidFrame);
    }
    Ok(FrameFormat {
        width,
        height,
        stride,
    })
}

struct LinearLock<'a>(&'a mf::IMFMediaBuffer);

impl Drop for LinearLock<'_> {
    fn drop(&mut self) {
        // SAFETY: This guard owns a successful lock on the still-live buffer.
        let _ = unsafe { self.0.Unlock() };
    }
}

struct PlaneLock<'a>(&'a mf::IMF2DBuffer2);

impl Drop for PlaneLock<'_> {
    fn drop(&mut self) {
        // SAFETY: This guard owns a successful 2D lock on the still-live buffer.
        let _ = unsafe { self.0.Unlock2D() };
    }
}

fn read_frame(sample: &mf::IMFSample, frame: FrameFormat) -> Result<CameraFrame> {
    // SAFETY: The callback gave us a valid sample and the returned interface owns its buffer.
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }?;
    let mut start = ptr::null_mut();
    let mut bytes = 0;
    let bgra = if let Ok(plane) = buffer.cast::<mf::IMF2DBuffer2>() {
        let mut top = ptr::null_mut();
        let mut stride = 0;
        // SAFETY: The four out-parameters are live; the guard keeps the returned memory locked.
        unsafe {
            plane.Lock2DSize(
                mf::MF2DBuffer_LockFlags_Read,
                &mut top,
                &mut stride,
                &mut start,
                &mut bytes,
            )?;
        }
        let _lock = PlaneLock(&plane);
        let offset = (top as usize)
            .checked_sub(start as usize)
            .ok_or(CameraError::InvalidFrame)?;
        if start.is_null() {
            return Err(CameraError::InvalidFrame);
        }
        // SAFETY: Windows returns bytes readable from start until the 2D lock is released.
        let storage = unsafe { slice::from_raw_parts(start, bytes as usize) };
        copy_rows(storage, offset, stride, frame)?
    } else {
        // SAFETY: The ordinary lock fills a pointer and initialized byte count for this buffer.
        unsafe { buffer.Lock(&mut start, None, Some(&mut bytes)) }?;
        let _lock = LinearLock(&buffer);
        if start.is_null() {
            return Err(CameraError::InvalidFrame);
        }
        let offset = if frame.stride < 0 {
            frame.stride.unsigned_abs() as usize * (frame.height - 1) as usize
        } else {
            0
        };
        // SAFETY: Windows returns bytes initialized from start until the lock is released.
        let storage = unsafe { slice::from_raw_parts(start, bytes as usize) };
        copy_rows(storage, offset, frame.stride, frame)?
    };
    Ok(CameraFrame {
        width: frame.width,
        height: frame.height,
        bgra,
    })
}

fn copy_rows(storage: &[u8], top: usize, stride: i32, frame: FrameFormat) -> Result<Vec<u8>> {
    let row_bytes = frame.width as usize * 4;
    if (stride.unsigned_abs() as usize) < row_bytes {
        return Err(CameraError::InvalidFrame);
    }
    let mut output = Vec::with_capacity(row_bytes * frame.height as usize);
    for row in 0..frame.height {
        let offset = (top as i64)
            .checked_add(i64::from(stride) * i64::from(row))
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(CameraError::InvalidFrame)?;
        let end = offset
            .checked_add(row_bytes)
            .ok_or(CameraError::InvalidFrame)?;
        output.extend_from_slice(storage.get(offset..end).ok_or(CameraError::InvalidFrame)?);
    }
    for pixel in output.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_pitch_returns_top_down_bgra() {
        let format = FrameFormat {
            width: 1,
            height: 2,
            stride: -8,
        };
        let image = [10, 20, 30, 0, 0, 0, 0, 0, 40, 50, 60, 0];
        assert_eq!(
            copy_rows(&image, 8, -8, format).unwrap(),
            [40, 50, 60, 255, 10, 20, 30, 255]
        );
        assert!(copy_rows(&image[..11], 8, -8, format).is_err());
    }
}
