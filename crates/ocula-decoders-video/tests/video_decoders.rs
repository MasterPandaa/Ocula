use std::path::PathBuf;

use ocula_core::{VideoCodec, VideoDecoder, VideoThumbnailOptions};
use ocula_decoders_video::{verify_lgpl_license, FfmpegVideoDecoder};

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn read_fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixture_path(name)).unwrap()
}

#[test]
fn ffmpeg_is_strictly_lgpl() {
    let lic = verify_lgpl_license().expect("FFmpeg must be LGPL-only");
    assert!(lic.contains("LGPL"), "unexpected license string: {lic}");
}

#[test]
fn probes_and_extracts_thumbnails_for_all_valid_video_fixtures() {
    let cases = [
        ("valid_hevc.mp4", VideoCodec::Hevc),
        ("valid_vp9.webm", VideoCodec::Vp9),
        ("valid_av1.mkv", VideoCodec::Av1),
        ("valid_prores.mov", VideoCodec::ProRes),
        ("valid_mpeg2.mpg", VideoCodec::Mpeg2),
        ("valid_flv.flv", VideoCodec::Flv1),
        ("valid_theora.ogv", VideoCodec::Theora),
    ];

    let decoder = FfmpegVideoDecoder;
    for (name, expected_codec) in cases {
        let data = read_fixture(name);
        let meta = decoder
            .probe(&data)
            .unwrap_or_else(|e| panic!("probe failed for {name}: {e}"));
        assert_eq!(meta.codec, expected_codec, "codec mismatch for {name}");
        assert_eq!(
            (meta.width, meta.height),
            (64, 64),
            "dims mismatch for {name}"
        );

        let thumb = decoder
            .decode_thumbnail(
                &data,
                &VideoThumbnailOptions {
                    max_edge: Some(32),
                    seek_percent: 10,
                },
            )
            .unwrap_or_else(|e| panic!("thumbnail failed for {name}: {e}"));
        assert_eq!(
            (thumb.width(), thumb.height()),
            (32, 32),
            "thumb dims mismatch for {name}"
        );
        assert_eq!(thumb.byte_len(), 32 * 32 * 4);
    }
}

#[test]
fn rejects_empty_and_corrupt_video_fixtures() {
    let decoder = FfmpegVideoDecoder;
    for name in [
        "empty.bin",
        "truncated.mp4",
        "truncated.mkv",
        "corrupt_video.webm",
    ] {
        let data = read_fixture(name);
        assert!(
            decoder.probe(&data).is_err(),
            "expected probe error for {name}"
        );
        assert!(
            decoder
                .decode_thumbnail(&data, &VideoThumbnailOptions::default())
                .is_err(),
            "expected thumbnail error for {name}"
        );
        assert!(
            ocula_decoders_video::VideoPlaybackSession::open(&data, true).is_err(),
            "expected session open error for {name}"
        );
    }
}

#[test]
fn playback_session_decodes_and_seeks_nv12_frames() {
    let cases = [
        ("valid_hevc.mp4", VideoCodec::Hevc),
        ("valid_vp9.webm", VideoCodec::Vp9),
        ("valid_av1.mkv", VideoCodec::Av1),
        ("valid_prores.mov", VideoCodec::ProRes),
        ("valid_mpeg2.mpg", VideoCodec::Mpeg2),
        ("valid_flv.flv", VideoCodec::Flv1),
        ("valid_theora.ogv", VideoCodec::Theora),
    ];

    for (name, expected_codec) in cases {
        let data = read_fixture(name);
        let mut session = ocula_decoders_video::VideoPlaybackSession::open(&data, true)
            .unwrap_or_else(|e| panic!("session open failed for {name}: {e}"));
        assert_eq!(session.metadata().codec, expected_codec);

        let first = session
            .next_nv12_frame()
            .unwrap_or_else(|e| panic!("first frame failed for {name}: {e}"))
            .unwrap_or_else(|| panic!("expected at least one NV12 frame for {name}"));
        assert_eq!((first.width(), first.height()), (64, 64));
        assert_eq!(first.byte_len(), 64 * 64 * 3 / 2);

        session
            .seek(5_000_000)
            .unwrap_or_else(|e| panic!("seek forward failed for {name}: {e}"));
        let after_seek = session
            .next_nv12_frame()
            .unwrap_or_else(|e| panic!("post-seek frame failed for {name}: {e}"))
            .unwrap_or_else(|| panic!("expected NV12 frame after seek for {name}"));
        assert_eq!(after_seek.byte_len(), 64 * 64 * 3 / 2);

        session
            .seek(0)
            .unwrap_or_else(|e| panic!("seek zero failed for {name}: {e}"));
        let back_to_zero = session
            .next_nv12_frame()
            .unwrap_or_else(|e| panic!("frame after seek(0) failed for {name}: {e}"))
            .unwrap_or_else(|| panic!("expected NV12 frame after seek(0) for {name}"));
        assert_eq!(back_to_zero.byte_len(), 64 * 64 * 3 / 2);
    }
}

#[test]
fn packet_decoder_decodes_demuxed_packets_and_flushes() {
    let cases = [
        ("valid_hevc.mp4", VideoCodec::Hevc),
        ("valid_vp9.webm", VideoCodec::Vp9),
        ("valid_av1.mkv", VideoCodec::Av1),
        ("valid_prores.mov", VideoCodec::ProRes),
        ("valid_mpeg2.mpg", VideoCodec::Mpeg2),
        ("valid_flv.flv", VideoCodec::Flv1),
        ("valid_theora.ogv", VideoCodec::Theora),
    ];

    for (name, expected_codec) in cases {
        let data = read_fixture(name);
        let demux = ocula_decoders_video::demux_video_packets(&data, 16)
            .unwrap_or_else(|e| panic!("demux failed for {name}: {e}"));
        assert_eq!(demux.metadata.codec, expected_codec);
        assert!(!demux.packets.is_empty(), "expected packets for {name}");

        let mut pkt_dec = ocula_decoders_video::VideoPacketDecoder::open(
            demux.metadata.codec,
            demux.metadata.width,
            demux.metadata.height,
            &demux.extradata,
            true,
        )
        .unwrap_or_else(|e| panic!("pktdec open failed for {name}: {e}"));

        let mut frames = 0usize;
        for pkt in &demux.packets {
            let _ = pkt_dec
                .send_packet(pkt)
                .unwrap_or_else(|e| panic!("send_packet failed for {name}: {e}"));
            while let ocula_decoders_video::PacketReceiveStatus::Frame(frame) = pkt_dec
                .receive_nv12_frame()
                .unwrap_or_else(|e| panic!("receive failed for {name}: {e}"))
            {
                assert_eq!(frame.byte_len(), 64 * 64 * 3 / 2);
                frames += 1;
            }
        }
        pkt_dec
            .send_drain()
            .unwrap_or_else(|e| panic!("drain failed for {name}: {e}"));
        while let ocula_decoders_video::PacketReceiveStatus::Frame(frame) = pkt_dec
            .receive_nv12_frame()
            .unwrap_or_else(|e| panic!("drain receive failed for {name}: {e}"))
        {
            assert_eq!(frame.byte_len(), 64 * 64 * 3 / 2);
            frames += 1;
        }
        assert!(frames >= 1, "expected decoded MFT frames for {name}");
        pkt_dec.flush();
    }
}

struct CursorStream {
    inner: std::io::Cursor<Vec<u8>>,
    len: u64,
}

impl CursorStream {
    fn new(data: Vec<u8>) -> Self {
        let len = data.len() as u64;
        Self {
            inner: std::io::Cursor::new(data),
            len,
        }
    }
}

impl ocula_decoders_video::VideoStreamSource for CursorStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        std::io::Read::read(&mut self.inner, buf)
    }

    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        std::io::Seek::seek(&mut self.inner, pos)
    }

    fn byte_len(&mut self) -> Option<u64> {
        Some(self.len)
    }
}

struct SlowStream {
    data: Vec<u8>,
    pos: usize,
    delay: std::time::Duration,
}

impl ocula_decoders_video::VideoStreamSource for SlowStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        std::thread::sleep(self.delay);
        if self.pos >= self.data.len() || buf.is_empty() {
            return Ok(0);
        }
        buf[0] = self.data[self.pos];
        self.pos += 1;
        Ok(1)
    }

    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        let next = match pos {
            std::io::SeekFrom::Start(p) => p as i64,
            std::io::SeekFrom::Current(d) => self.pos as i64 + d,
            std::io::SeekFrom::End(d) => self.data.len() as i64 + d,
        };
        if next < 0 || next as usize > self.data.len() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid seek",
            ));
        }
        self.pos = next as usize;
        Ok(self.pos as u64)
    }

    fn byte_len(&mut self) -> Option<u64> {
        Some(self.data.len() as u64)
    }
}

#[test]
fn streaming_probe_thumbnail_and_session_succeed() {
    let data = read_fixture("valid_hevc.mp4");
    let decoder = FfmpegVideoDecoder;

    let mut probe_src = CursorStream::new(data.clone());
    let meta = decoder
        .probe_stream(&mut probe_src, ocula_core::DEFAULT_VIDEO_THUMBNAIL_TIMEOUT)
        .unwrap();
    assert_eq!(meta.codec, VideoCodec::Hevc);
    assert_eq!((meta.width, meta.height), (64, 64));

    let mut thumb_src = CursorStream::new(data.clone());
    let thumb = decoder
        .decode_thumbnail_stream(
            &mut thumb_src,
            &VideoThumbnailOptions {
                max_edge: Some(32),
                seek_percent: 10,
            },
            ocula_core::DEFAULT_VIDEO_THUMBNAIL_TIMEOUT,
        )
        .unwrap();
    assert_eq!((thumb.width(), thumb.height()), (32, 32));

    let mut session = ocula_decoders_video::VideoPlaybackSession::open_stream(
        Box::new(CursorStream::new(data)),
        true,
        ocula_core::DEFAULT_VIDEO_OPEN_TIMEOUT,
    )
    .unwrap();
    let frame = session.next_nv12_frame().unwrap().unwrap();
    assert_eq!((frame.width(), frame.height()), (64, 64));
}

#[test]
fn ffmpeg_interrupt_callback_aborts_slow_stream() {
    let mut slow = SlowStream {
        data: vec![0xAAu8; 4096],
        pos: 0,
        delay: std::time::Duration::from_millis(40),
    };
    let start = std::time::Instant::now();
    let err = FfmpegVideoDecoder
        .probe_stream(&mut slow, std::time::Duration::from_millis(80))
        .unwrap_err();
    let elapsed = start.elapsed();

    assert!(
        matches!(err, ocula_core::OculaError::Timeout { .. }),
        "expected Timeout error, got {err:?}"
    );
    assert!(
        elapsed < std::time::Duration::from_millis(1000),
        "FFmpeg interrupt callback took too long: {elapsed:?}"
    );
}
