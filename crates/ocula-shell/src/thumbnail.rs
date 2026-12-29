use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

use ocula_core::{
    sniff_format, sniff_video_container, VideoThumbnailOptions, DEFAULT_IMAGE_THUMBNAIL_TIMEOUT,
    DEFAULT_VIDEO_THUMBNAIL_TIMEOUT,
};
use ocula_decoders_video::FfmpegVideoDecoder;
use windows::core::{implement, Error, Result};
use windows::Win32::Foundation::{E_FAIL, E_POINTER, E_UNEXPECTED};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::{IStream, STREAM_SEEK_SET};
use windows::Win32::UI::Shell::PropertiesSystem::IInitializeWithStream_Impl;
use windows::Win32::UI::Shell::{
    IThumbnailProvider, IThumbnailProvider_Impl, WTSAT_ARGB, WTS_ALPHATYPE,
};

use crate::bitmap::{create_hbitmap_from_bgra8, downscale_bgra8_if_needed};
use crate::stream::{read_istream_prefix, read_istream_streaming, IStreamVideoSource};
use crate::{
    debug_log, decrement_active_objects, increment_active_objects, ocula_err_to_shell_hr,
    SendSyncCom,
};

const THUMB_SNIFF_LEN: usize = 65_536;

#[derive(Clone, Copy)]
enum MediaKind {
    Image,
    Video,
}

struct InitStreamState {
    stream: SendSyncCom<IStream>,
    kind: MediaKind,
}

#[implement(
    windows::Win32::UI::Shell::PropertiesSystem::IInitializeWithStream,
    IThumbnailProvider
)]
pub struct OculaThumbnailProvider {
    state: Mutex<Option<InitStreamState>>,
}

impl Default for OculaThumbnailProvider {
    fn default() -> Self {
        increment_active_objects();
        Self {
            state: Mutex::new(None),
        }
    }
}

impl Drop for OculaThumbnailProvider {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

impl OculaThumbnailProvider {
    fn decode_from_stream(
        stream: &IStream,
        kind: MediaKind,
        max_edge: u32,
    ) -> ocula_core::Result<ocula_core::DecodedFrame> {
        // SAFETY: Rewind stream before decoding from the beginning.
        let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };

        let frame = match kind {
            MediaKind::Image => {
                let bytes = read_istream_streaming(stream)?;
                crate::image_bridge::decode_image_via_wic(
                    &bytes,
                    max_edge,
                    true,
                    DEFAULT_IMAGE_THUMBNAIL_TIMEOUT,
                )?
            }
            MediaKind::Video => {
                let options = VideoThumbnailOptions {
                    max_edge: (max_edge > 0).then_some(max_edge),
                    seek_percent: 10,
                };
                let mut src = IStreamVideoSource::new(stream);
                FfmpegVideoDecoder.decode_thumbnail_stream(
                    &mut src,
                    &options,
                    DEFAULT_VIDEO_THUMBNAIL_TIMEOUT,
                )?
            }
        };

        downscale_bgra8_if_needed(frame, max_edge)
    }
}

impl IInitializeWithStream_Impl for OculaThumbnailProvider_Impl {
    fn Initialize(&self, pstream: windows::core::Ref<IStream>, _grfmode: u32) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let stream = pstream.as_ref().ok_or_else(|| Error::from(E_POINTER))?;
            let prefix = read_istream_prefix(stream, THUMB_SNIFF_LEN).map_err(|err| {
                debug_log(&format!(
                    "OculaThumbnailProvider::Initialize sniff failed: {err}"
                ));
                ocula_err_to_shell_hr(&err)
            })?;

            let kind = if sniff_format(&prefix).is_some() {
                MediaKind::Image
            } else if sniff_video_container(&prefix) {
                MediaKind::Video
            } else {
                return Err(Error::from(E_FAIL));
            };

            let mut guard = self.state.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
            *guard = Some(InitStreamState {
                stream: SendSyncCom(stream.clone()),
                kind,
            });
            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaThumbnailProvider::Initialize");
                Err(Error::from(E_FAIL))
            }
        }
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IThumbnailProvider_Impl for OculaThumbnailProvider_Impl {
    fn GetThumbnail(
        &self,
        cx: u32,
        phbmp: *mut HBITMAP,
        pdwalpha: *mut WTS_ALPHATYPE,
    ) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if phbmp.is_null() || pdwalpha.is_null() {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: Caller-provided non-null output pointers are initialized before any fallible step.
            unsafe {
                *phbmp = HBITMAP::default();
                *pdwalpha = WTSAT_ARGB;
            }

            let (stream, kind) = {
                let guard = self.state.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
                let init = guard.as_ref().ok_or_else(|| Error::from(E_UNEXPECTED))?;
                (init.stream.clone(), init.kind)
            };

            let frame =
                OculaThumbnailProvider::decode_from_stream(&stream.0, kind, cx).map_err(|err| {
                    debug_log(&format!(
                        "OculaThumbnailProvider::GetThumbnail decode failed: {err}"
                    ));
                    ocula_err_to_shell_hr(&err)
                })?;
            let hbitmap = create_hbitmap_from_bgra8(&frame)?;

            // SAFETY: `phbmp` and `pdwalpha` were validated non-null above.
            unsafe {
                *phbmp = hbitmap;
                *pdwalpha = WTSAT_ARGB;
            }
            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaThumbnailProvider::GetThumbnail");
                Err(Error::from(E_FAIL))
            }
        }
    }
}
