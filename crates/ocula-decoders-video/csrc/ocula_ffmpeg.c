#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavformat/avio.h>
#include <libavutil/avutil.h>
#include <libavutil/error.h>
#include <libavutil/hwcontext.h>
#if defined(_WIN32)
#include <libavutil/hwcontext_d3d11va.h>
#endif
#include <libavutil/imgutils.h>
#include <libavutil/log.h>
#include <libavutil/mem.h>
#include <libavutil/time.h>
#include <libswscale/swscale.h>

#include <limits.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define OCULA_FF_OK 0
#define OCULA_FF_ERR_INVALID_ARG 1
#define OCULA_FF_ERR_OPEN_FAILED 2
#define OCULA_FF_ERR_NO_VIDEO_STREAM 3
#define OCULA_FF_ERR_UNSUPPORTED_CODEC 4
#define OCULA_FF_ERR_DECODE_FAILED 5
#define OCULA_FF_ERR_ZERO_DIM 6
#define OCULA_FF_ERR_DIM_EXCEEDED 7
#define OCULA_FF_ERR_MEMORY_LIMIT 8
#define OCULA_FF_ERR_ALLOC_FAILED 9
#define OCULA_FF_EOF 10
#define OCULA_FF_AGAIN 11
#define OCULA_FF_ERR_TIMEOUT 12

#define OCULA_SEEK_SET 0
#define OCULA_SEEK_CUR 1
#define OCULA_SEEK_END 2
#define OCULA_SEEK_SIZE 3

#define OCULA_CODEC_HEVC (1u << 0)
#define OCULA_CODEC_AV1 (1u << 1)
#define OCULA_CODEC_VP9 (1u << 2)
#define OCULA_CODEC_MPEG2 (1u << 3)
#define OCULA_CODEC_FLV (1u << 4)
#define OCULA_CODEC_PRORES (1u << 5)
#define OCULA_CODEC_DNXHD (1u << 6)
#define OCULA_CODEC_REALVIDEO (1u << 7)
#define OCULA_CODEC_THEORA (1u << 8)

#define OCULA_AVIO_BUF_SIZE (256 * 1024)
#define OCULA_MAX_PACKETS_PER_PASS 512
#define OCULA_DEFAULT_THUMB_TIMEOUT_MS 2000u
#define OCULA_DEFAULT_OPEN_TIMEOUT_MS 10000u
#define OCULA_DEFAULT_OP_TIMEOUT_MS 10000u

typedef int (*OculaStreamReadFn)(void *opaque, uint8_t *buf, int buf_size);
typedef int64_t (*OculaStreamSeekFn)(void *opaque, int64_t offset, int whence);
typedef void (*OculaStreamDropFn)(void *opaque);

typedef struct OculaTimeoutState {
    int64_t deadline_us; /* 0 = disabled */
    int timed_out;
} OculaTimeoutState;

typedef struct OculaStreamBridge {
    void *opaque;
    OculaStreamReadFn read_fn;
    OculaStreamSeekFn seek_fn;
    OculaStreamDropFn drop_fn;
    OculaTimeoutState *timeout;
} OculaStreamBridge;

typedef struct OculaMemReader {
    const uint8_t *data;
    size_t len;
    size_t pos;
} OculaMemReader;

typedef struct OculaVideoProbe {
    uint32_t width;
    uint32_t height;
    int64_t duration_us; /* -1 when unavailable */
    uint32_t fps_num;
    uint32_t fps_den;
    int64_t bit_rate; /* -1 when unavailable */
    uint32_t codec_id;
    char codec_name[64];
    char container_name[64];
} OculaVideoProbe;

typedef struct OculaBgraFrame {
    uint32_t width;
    uint32_t height;
    uint8_t *data;
    size_t data_len;
} OculaBgraFrame;

typedef struct OculaNv12Frame {
    uint32_t width;
    uint32_t height;
    int64_t pts_100ns;
    int64_t duration_100ns;
    uint32_t is_keyframe;
    uint32_t hw_accelerated;
    uint8_t *data;
    size_t data_len;
} OculaNv12Frame;

typedef struct OculaDemuxPacket {
    uint8_t *data;
    size_t data_len;
    int64_t pts_100ns;
    int64_t duration_100ns;
    uint32_t is_keyframe;
} OculaDemuxPacket;

typedef struct OculaVideoSession {
    uint8_t *buf;
    size_t buf_len;
    OculaMemReader reader;
    OculaStreamBridge stream;
    int uses_stream;
    OculaTimeoutState timeout;
    AVFormatContext *fmt;
    AVIOContext *avio;
    AVCodecContext *codec_ctx;
    const AVCodec *codec;
    AVBufferRef *hw_dev;
    AVPacket *pkt;
    AVFrame *frame;
    int stream_idx;
    int flushing;
    int eof;
    int hw_enabled;
    int received_any_frame;
    uint32_t max_dim_limit;
    uint64_t max_buf_bytes;
    int64_t last_pts_100ns;
    int64_t default_frame_dur_100ns;
} OculaVideoSession;

typedef struct OculaPacketDecoder {
    AVCodecContext *codec_ctx;
    const AVCodec *codec;
    enum AVCodecID codec_id;
    AVBufferRef *hw_dev;
    AVPacket *pkt;
    AVFrame *frame;
    uint8_t *extradata;
    size_t extradata_len;
    uint32_t width;
    uint32_t height;
    uint32_t max_dim_limit;
    uint64_t max_buf_bytes;
    int hw_enabled;
    int received_any_frame;
} OculaPacketDecoder;

static int g_ff_log_initialized = 0;

static void ocula_init_ff_log(void) {
    if (!g_ff_log_initialized) {
        av_log_set_level(AV_LOG_QUIET);
        g_ff_log_initialized = 1;
    }
}

static void ocula_set_err(char *err_buf, size_t err_cap, const char *msg) {
    if (err_buf == NULL || err_cap == 0) {
        return;
    }
    if (msg == NULL) {
        err_buf[0] = '\0';
        return;
    }
    size_t len = strlen(msg);
    if (len >= err_cap) {
        len = err_cap - 1;
    }
    memcpy(err_buf, msg, len);
    err_buf[len] = '\0';
}

static void ocula_set_averr(char *err_buf, size_t err_cap, const char *prefix, int averr) {
    if (err_buf == NULL || err_cap == 0) {
        return;
    }
    char detail[128];
    if (av_strerror(averr, detail, sizeof(detail)) != 0) {
        snprintf(detail, sizeof(detail), "error code %d", averr);
    }
    snprintf(err_buf, err_cap, "%s: %s", prefix, detail);
}

static void ocula_copy_cstr(char *dst, size_t dst_cap, const char *src) {
    if (dst == NULL || dst_cap == 0) {
        return;
    }
    if (src == NULL) {
        dst[0] = '\0';
        return;
    }
    size_t len = strlen(src);
    if (len >= dst_cap) {
        len = dst_cap - 1;
    }
    memcpy(dst, src, len);
    dst[len] = '\0';
}

static uint32_t ocula_map_codec_kind(enum AVCodecID id) {
    switch (id) {
        case AV_CODEC_ID_HEVC:
            return 1;
        case AV_CODEC_ID_AV1:
            return 2;
        case AV_CODEC_ID_VP9:
            return 3;
        case AV_CODEC_ID_MPEG2VIDEO:
            return 4;
        case AV_CODEC_ID_H264:
            return 5;
        case AV_CODEC_ID_FLV1:
            return 6;
        case AV_CODEC_ID_VP6:
        case AV_CODEC_ID_VP6F:
        case AV_CODEC_ID_VP6A:
            return 7;
        case AV_CODEC_ID_PRORES:
            return 8;
        case AV_CODEC_ID_DNXHD:
            return 9;
        case AV_CODEC_ID_RV40:
            return 10;
        case AV_CODEC_ID_RV30:
            return 12;
        case AV_CODEC_ID_THEORA:
            return 11;
        default:
            return 0;
    }
}

static enum AVCodecID ocula_codec_kind_to_avcodec(uint32_t kind) {
    switch (kind) {
        case 1:
            return AV_CODEC_ID_HEVC;
        case 2:
            return AV_CODEC_ID_AV1;
        case 3:
            return AV_CODEC_ID_VP9;
        case 4:
            return AV_CODEC_ID_MPEG2VIDEO;
        case 5:
            return AV_CODEC_ID_H264;
        case 6:
            return AV_CODEC_ID_FLV1;
        case 7:
            return AV_CODEC_ID_VP6F;
        case 8:
            return AV_CODEC_ID_PRORES;
        case 9:
            return AV_CODEC_ID_DNXHD;
        case 10:
            return AV_CODEC_ID_RV40;
        case 11:
            return AV_CODEC_ID_THEORA;
        case 12:
            return AV_CODEC_ID_RV30;
        default:
            return AV_CODEC_ID_NONE;
    }
}

static int ocula_is_codec_allowed(enum AVCodecID id, uint32_t mask) {
    switch (id) {
        case AV_CODEC_ID_HEVC:
            return (mask & OCULA_CODEC_HEVC) != 0;
        case AV_CODEC_ID_AV1:
            return (mask & OCULA_CODEC_AV1) != 0;
        case AV_CODEC_ID_VP9:
            return (mask & OCULA_CODEC_VP9) != 0;
        case AV_CODEC_ID_MPEG2VIDEO:
            return (mask & OCULA_CODEC_MPEG2) != 0;
        case AV_CODEC_ID_FLV1:
        case AV_CODEC_ID_VP6:
        case AV_CODEC_ID_VP6F:
        case AV_CODEC_ID_VP6A:
        case AV_CODEC_ID_H264:
            return (mask & OCULA_CODEC_FLV) != 0;
        case AV_CODEC_ID_PRORES:
            return (mask & OCULA_CODEC_PRORES) != 0;
        case AV_CODEC_ID_DNXHD:
            return (mask & OCULA_CODEC_DNXHD) != 0;
        case AV_CODEC_ID_RV30:
        case AV_CODEC_ID_RV40:
            return (mask & OCULA_CODEC_REALVIDEO) != 0;
        case AV_CODEC_ID_THEORA:
            return (mask & OCULA_CODEC_THEORA) != 0;
        default:
            return 1;
    }
}

static int ocula_avio_read(void *opaque, uint8_t *buf, int buf_size) {
    OculaMemReader *r = (OculaMemReader *)opaque;
    if (r == NULL || buf == NULL || buf_size <= 0) {
        return AVERROR_EOF;
    }
    if (r->pos >= r->len) {
        return AVERROR_EOF;
    }
    size_t remaining = r->len - r->pos;
    size_t to_read = (size_t)buf_size;
    if (to_read > remaining) {
        to_read = remaining;
    }
    memcpy(buf, r->data + r->pos, to_read);
    r->pos += to_read;
    return (int)to_read;
}

static int64_t ocula_avio_seek(void *opaque, int64_t offset, int whence) {
    OculaMemReader *r = (OculaMemReader *)opaque;
    if (r == NULL) {
        return AVERROR(EINVAL);
    }
    if (whence == AVSEEK_SIZE) {
        if (r->len > (size_t)INT64_MAX) {
            return AVERROR(EOVERFLOW);
        }
        return (int64_t)r->len;
    }
    int mode = whence & ~AVSEEK_FORCE;
    int64_t base = 0;
    if (mode == SEEK_SET) {
        base = 0;
    } else if (mode == SEEK_CUR) {
        base = (int64_t)r->pos;
    } else if (mode == SEEK_END) {
        base = (int64_t)r->len;
    } else {
        return AVERROR(EINVAL);
    }

    if ((offset > 0 && base > INT64_MAX - offset) || (offset < 0 && base < -offset)) {
        return AVERROR(EINVAL);
    }
    int64_t target = base + offset;
    if (target < 0 || (uint64_t)target > (uint64_t)r->len) {
        return AVERROR(EINVAL);
    }
    r->pos = (size_t)target;
    return target;
}

static void ocula_timeout_arm(OculaTimeoutState *ts, uint32_t timeout_ms) {
    if (ts == NULL) {
        return;
    }
    ts->timed_out = 0;
    if (timeout_ms == 0) {
        ts->deadline_us = 0;
        return;
    }
    ts->deadline_us = av_gettime_relative() + ((int64_t)timeout_ms * 1000LL);
}

static void ocula_timeout_clear(OculaTimeoutState *ts) {
    if (ts == NULL) {
        return;
    }
    ts->deadline_us = 0;
    ts->timed_out = 0;
}

static int ocula_interrupt_cb(void *opaque) {
    OculaTimeoutState *ts = (OculaTimeoutState *)opaque;
    if (ts == NULL || ts->deadline_us <= 0) {
        return 0;
    }
    if (ts->timed_out) {
        return 1;
    }
    if (av_gettime_relative() >= ts->deadline_us) {
        ts->timed_out = 1;
        return 1;
    }
    return 0;
}

static int ocula_stream_avio_read(void *opaque, uint8_t *buf, int buf_size) {
    OculaStreamBridge *b = (OculaStreamBridge *)opaque;
    if (b == NULL || b->read_fn == NULL || buf == NULL || buf_size <= 0) {
        return AVERROR_EOF;
    }
    if (b->timeout != NULL && ocula_interrupt_cb(b->timeout)) {
        return AVERROR_EXIT;
    }
    int n = b->read_fn(b->opaque, buf, buf_size);
    if (b->timeout != NULL && ocula_interrupt_cb(b->timeout)) {
        return AVERROR_EXIT;
    }
    if (n > 0) {
        return n;
    }
    if (n == 0) {
        return AVERROR_EOF;
    }
    return AVERROR(EIO);
}

static int64_t ocula_stream_avio_seek(void *opaque, int64_t offset, int whence) {
    OculaStreamBridge *b = (OculaStreamBridge *)opaque;
    if (b == NULL || b->seek_fn == NULL) {
        return AVERROR(EINVAL);
    }
    if (b->timeout != NULL && ocula_interrupt_cb(b->timeout)) {
        return AVERROR_EXIT;
    }
    int mapped = 0;
    if (whence == AVSEEK_SIZE) {
        mapped = OCULA_SEEK_SIZE;
    } else {
        int mode = whence & ~AVSEEK_FORCE;
        if (mode == SEEK_SET) {
            mapped = OCULA_SEEK_SET;
        } else if (mode == SEEK_CUR) {
            mapped = OCULA_SEEK_CUR;
        } else if (mode == SEEK_END) {
            mapped = OCULA_SEEK_END;
        } else {
            return AVERROR(EINVAL);
        }
    }
    int64_t pos = b->seek_fn(b->opaque, offset, mapped);
    if (pos < 0) {
        return AVERROR(EINVAL);
    }
    return pos;
}

static int ocula_open_format_custom(
    void *io_opaque,
    int (*read_cb)(void *opaque, uint8_t *buf, int buf_size),
    int64_t (*seek_cb)(void *opaque, int64_t offset, int whence),
    OculaTimeoutState *timeout,
    AVFormatContext **out_fmt,
    AVIOContext **out_avio,
    char *err_buf,
    size_t err_cap
) {
    uint8_t *avio_buf = (uint8_t *)av_malloc(OCULA_AVIO_BUF_SIZE);
    if (avio_buf == NULL) {
        ocula_set_err(err_buf, err_cap, "failed to allocate AVIO buffer");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    AVIOContext *avio = avio_alloc_context(
        avio_buf,
        OCULA_AVIO_BUF_SIZE,
        0,
        io_opaque,
        read_cb,
        NULL,
        seek_cb
    );
    if (avio == NULL) {
        av_free(avio_buf);
        ocula_set_err(err_buf, err_cap, "failed to allocate AVIOContext");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    AVFormatContext *fmt = avformat_alloc_context();
    if (fmt == NULL) {
        av_freep(&avio->buffer);
        avio_context_free(&avio);
        ocula_set_err(err_buf, err_cap, "failed to allocate AVFormatContext");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    fmt->pb = avio;
    fmt->flags |= AVFMT_FLAG_CUSTOM_IO;
    if (timeout != NULL) {
        fmt->interrupt_callback.callback = ocula_interrupt_cb;
        fmt->interrupt_callback.opaque = timeout;
    }

    AVDictionary *open_opts = NULL;
    av_dict_set(&open_opts, "protocol_whitelist", "none", 0);
    av_dict_set(
        &open_opts,
        "format_whitelist",
        "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,flv,ogg,rm,mxf,mpeg,mpegts,mpegvideo",
        0
    );
    int ret = avformat_open_input(&fmt, NULL, NULL, &open_opts);
    av_dict_free(&open_opts);
    if (ret < 0) {
        /* avformat_open_input frees fmt on failure, but not our custom AVIOContext. */
        av_freep(&avio->buffer);
        avio_context_free(&avio);
        if ((timeout != NULL && timeout->timed_out) || ret == AVERROR_EXIT) {
            ocula_set_err(err_buf, err_cap, "video open timed out");
            return OCULA_FF_ERR_TIMEOUT;
        }
        ocula_set_averr(err_buf, err_cap, "avformat_open_input failed", ret);
        return OCULA_FF_ERR_OPEN_FAILED;
    }

    if (timeout != NULL && ocula_interrupt_cb(timeout)) {
        avformat_close_input(&fmt);
        av_freep(&avio->buffer);
        avio_context_free(&avio);
        ocula_set_err(err_buf, err_cap, "video open timed out");
        return OCULA_FF_ERR_TIMEOUT;
    }

    ret = avformat_find_stream_info(fmt, NULL);
    if (ret < 0) {
        avformat_close_input(&fmt);
        av_freep(&avio->buffer);
        avio_context_free(&avio);
        if ((timeout != NULL && timeout->timed_out) || ret == AVERROR_EXIT) {
            ocula_set_err(err_buf, err_cap, "video stream probe timed out");
            return OCULA_FF_ERR_TIMEOUT;
        }
        ocula_set_averr(err_buf, err_cap, "avformat_find_stream_info failed", ret);
        return OCULA_FF_ERR_OPEN_FAILED;
    }

    if (timeout != NULL && ocula_interrupt_cb(timeout)) {
        avformat_close_input(&fmt);
        av_freep(&avio->buffer);
        avio_context_free(&avio);
        ocula_set_err(err_buf, err_cap, "video stream probe timed out");
        return OCULA_FF_ERR_TIMEOUT;
    }

    *out_fmt = fmt;
    *out_avio = avio;
    return OCULA_FF_OK;
}

static int ocula_open_format(
    OculaMemReader *reader,
    AVFormatContext **out_fmt,
    AVIOContext **out_avio,
    char *err_buf,
    size_t err_cap
) {
    return ocula_open_format_custom(
        reader,
        ocula_avio_read,
        ocula_avio_seek,
        NULL,
        out_fmt,
        out_avio,
        err_buf,
        err_cap
    );
}

static void ocula_close_format(AVFormatContext **fmt, AVIOContext **avio) {
    if (fmt != NULL && *fmt != NULL) {
        avformat_close_input(fmt);
    }
    if (avio != NULL && *avio != NULL) {
        av_freep(&(*avio)->buffer);
        avio_context_free(avio);
    }
}

static int ocula_validate_dims(
    uint32_t width,
    uint32_t height,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    size_t *out_bytes
) {
    if (width == 0 || height == 0) {
        return OCULA_FF_ERR_ZERO_DIM;
    }
    if (width > max_dim_limit || height > max_dim_limit) {
        return OCULA_FF_ERR_DIM_EXCEEDED;
    }
    uint64_t pixels = (uint64_t)width * (uint64_t)height;
    if (pixels > max_buf_bytes / 4u) {
        return OCULA_FF_ERR_MEMORY_LIMIT;
    }
    uint64_t bytes = pixels * 4u;
    if (bytes > (uint64_t)SIZE_MAX) {
        return OCULA_FF_ERR_MEMORY_LIMIT;
    }
    if (out_bytes != NULL) {
        *out_bytes = (size_t)bytes;
    }
    return OCULA_FF_OK;
}

static int ocula_decode_one_frame(
    AVFormatContext *fmt,
    int stream_idx,
    AVCodecContext *codec_ctx,
    AVPacket *pkt,
    AVFrame *frame,
    int prefer_keyframe,
    OculaTimeoutState *timeout
) {
    int packets_seen = 0;
    AVFrame *fallback_frame = NULL;
    int got_fallback = 0;

    while (packets_seen < OCULA_MAX_PACKETS_PER_PASS) {
        if (timeout != NULL && ocula_interrupt_cb(timeout)) {
            break;
        }
        int r = av_read_frame(fmt, pkt);
        if (r < 0) {
            break;
        }
        if (pkt->stream_index != stream_idx) {
            av_packet_unref(pkt);
            continue;
        }
        packets_seen++;

        int send_ret = avcodec_send_packet(codec_ctx, pkt);
        av_packet_unref(pkt);
        if (send_ret < 0 && send_ret != AVERROR(EAGAIN)) {
            continue;
        }

        while (1) {
            if (timeout != NULL && ocula_interrupt_cb(timeout)) {
                break;
            }
            int recv_ret = avcodec_receive_frame(codec_ctx, frame);
            if (recv_ret == AVERROR(EAGAIN) || recv_ret == AVERROR_EOF) {
                break;
            }
            if (recv_ret < 0) {
                break;
            }
            if (!prefer_keyframe || (frame->flags & AV_FRAME_FLAG_KEY) != 0) {
                if (fallback_frame != NULL) {
                    av_frame_free(&fallback_frame);
                }
                return 1;
            }
            if (!got_fallback) {
                fallback_frame = av_frame_clone(frame);
                got_fallback = (fallback_frame != NULL);
            }
        }
    }

    if (timeout != NULL && timeout->timed_out) {
        if (fallback_frame != NULL) {
            av_frame_free(&fallback_frame);
        }
        return 0;
    }

    /* Flush decoder to capture delayed frames for short streams. */
    if (avcodec_send_packet(codec_ctx, NULL) >= 0) {
        while (avcodec_receive_frame(codec_ctx, frame) >= 0) {
            if (fallback_frame != NULL) {
                av_frame_free(&fallback_frame);
            }
            return 1;
        }
    }

    if (got_fallback && fallback_frame != NULL) {
        av_frame_unref(frame);
        av_frame_move_ref(frame, fallback_frame);
        av_frame_free(&fallback_frame);
        return 1;
    }

    if (fallback_frame != NULL) {
        av_frame_free(&fallback_frame);
    }
    return 0;
}

const char *ocula_ff_avcodec_license(void) {
    ocula_init_ff_log();
    return avcodec_license();
}

const char *ocula_ff_avformat_license(void) {
    ocula_init_ff_log();
    return avformat_license();
}

const char *ocula_ff_avutil_license(void) {
    ocula_init_ff_log();
    return avutil_license();
}

const char *ocula_ff_swscale_license(void) {
    ocula_init_ff_log();
    return swscale_license();
}

const char *ocula_ff_avcodec_configuration(void) {
    ocula_init_ff_log();
    return avcodec_configuration();
}

void ocula_ff_free_frame(uint8_t *ptr) {
    if (ptr != NULL) {
        av_free(ptr);
    }
}

static int ocula_probe_impl(
    void *io_opaque,
    int (*read_cb)(void *opaque, uint8_t *buf, int buf_size),
    int64_t (*seek_cb)(void *opaque, int64_t offset, int whence),
    uint32_t timeout_ms,
    OculaVideoProbe *out_info,
    char *err_buf,
    size_t err_cap
) {
    memset(out_info, 0, sizeof(*out_info));
    out_info->duration_us = -1;
    out_info->bit_rate = -1;

    OculaTimeoutState timeout = { 0, 0 };
    ocula_timeout_arm(&timeout, timeout_ms);

    AVFormatContext *fmt = NULL;
    AVIOContext *avio = NULL;
    if (read_cb == ocula_stream_avio_read && io_opaque != NULL) {
        ((OculaStreamBridge *)io_opaque)->timeout = &timeout;
    }

    int rc = ocula_open_format_custom(
        io_opaque,
        read_cb,
        seek_cb,
        &timeout,
        &fmt,
        &avio,
        err_buf,
        err_cap
    );
    if (rc != OCULA_FF_OK) {
        return rc;
    }

    int stream_idx = av_find_best_stream(fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (stream_idx < 0) {
        ocula_close_format(&fmt, &avio);
        if (timeout.timed_out) {
            ocula_set_err(err_buf, err_cap, "video probe timed out");
            return OCULA_FF_ERR_TIMEOUT;
        }
        ocula_set_err(err_buf, err_cap, "no video stream found in container");
        return OCULA_FF_ERR_NO_VIDEO_STREAM;
    }

    AVStream *stream = fmt->streams[stream_idx];
    AVCodecParameters *par = stream->codecpar;
    if (par->width <= 0 || par->height <= 0) {
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "video stream reported zero dimensions");
        return OCULA_FF_ERR_ZERO_DIM;
    }

    out_info->width = (uint32_t)par->width;
    out_info->height = (uint32_t)par->height;

    if (fmt->duration != AV_NOPTS_VALUE && fmt->duration > 0) {
        out_info->duration_us = fmt->duration;
    } else if (stream->duration != AV_NOPTS_VALUE && stream->duration > 0) {
        out_info->duration_us = av_rescale_q(stream->duration, stream->time_base, AV_TIME_BASE_Q);
    }

    AVRational fr = stream->avg_frame_rate;
    if (fr.num <= 0 || fr.den <= 0) {
        fr = stream->r_frame_rate;
    }
    if (fr.num > 0 && fr.den > 0) {
        out_info->fps_num = (uint32_t)fr.num;
        out_info->fps_den = (uint32_t)fr.den;
    }

    if (par->bit_rate > 0) {
        out_info->bit_rate = par->bit_rate;
    } else if (fmt->bit_rate > 0) {
        out_info->bit_rate = fmt->bit_rate;
    }

    out_info->codec_id = ocula_map_codec_kind(par->codec_id);
    ocula_copy_cstr(out_info->codec_name, sizeof(out_info->codec_name), avcodec_get_name(par->codec_id));
    if (fmt->iformat != NULL) {
        ocula_copy_cstr(out_info->container_name, sizeof(out_info->container_name), fmt->iformat->name);
    }

    ocula_close_format(&fmt, &avio);
    return OCULA_FF_OK;
}

int ocula_ff_probe_memory(
    const uint8_t *data,
    size_t len,
    OculaVideoProbe *out_info,
    char *err_buf,
    size_t err_cap
) {
    ocula_init_ff_log();
    if (data == NULL || len == 0 || out_info == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid probe arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    OculaMemReader reader = { data, len, 0 };
    return ocula_probe_impl(
        &reader,
        ocula_avio_read,
        ocula_avio_seek,
        OCULA_DEFAULT_THUMB_TIMEOUT_MS,
        out_info,
        err_buf,
        err_cap
    );
}

int ocula_ff_probe_stream(
    void *io_opaque,
    OculaStreamReadFn read_fn,
    OculaStreamSeekFn seek_fn,
    uint32_t timeout_ms,
    OculaVideoProbe *out_info,
    char *err_buf,
    size_t err_cap
) {
    ocula_init_ff_log();
    if (read_fn == NULL || seek_fn == NULL || out_info == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid stream probe arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    OculaStreamBridge bridge = { io_opaque, read_fn, seek_fn, NULL, NULL };
    return ocula_probe_impl(
        &bridge,
        ocula_stream_avio_read,
        ocula_stream_avio_seek,
        timeout_ms > 0 ? timeout_ms : OCULA_DEFAULT_THUMB_TIMEOUT_MS,
        out_info,
        err_buf,
        err_cap
    );
}

static int ocula_decode_thumbnail_impl(
    void *io_opaque,
    int (*read_cb)(void *opaque, uint8_t *buf, int buf_size),
    int64_t (*seek_cb)(void *opaque, int64_t offset, int whence),
    uint32_t max_edge,
    uint32_t seek_percent,
    uint32_t allowed_codec_mask,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    uint32_t timeout_ms,
    OculaBgraFrame *out_frame,
    char *err_buf,
    size_t err_cap
) {
    memset(out_frame, 0, sizeof(*out_frame));

    OculaTimeoutState timeout = { 0, 0 };
    ocula_timeout_arm(&timeout, timeout_ms);

    AVFormatContext *fmt = NULL;
    AVIOContext *avio = NULL;
    if (read_cb == ocula_stream_avio_read && io_opaque != NULL) {
        ((OculaStreamBridge *)io_opaque)->timeout = &timeout;
    }

    int rc = ocula_open_format_custom(
        io_opaque,
        read_cb,
        seek_cb,
        &timeout,
        &fmt,
        &avio,
        err_buf,
        err_cap
    );
    if (rc != OCULA_FF_OK) {
        return rc;
    }

    const AVCodec *codec = NULL;
    int stream_idx = av_find_best_stream(fmt, AVMEDIA_TYPE_VIDEO, -1, -1, &codec, 0);
    if (stream_idx < 0 || codec == NULL) {
        ocula_close_format(&fmt, &avio);
        if (timeout.timed_out) {
            ocula_set_err(err_buf, err_cap, "video thumbnail timed out");
            return OCULA_FF_ERR_TIMEOUT;
        }
        ocula_set_err(err_buf, err_cap, "no decodable video stream found");
        return OCULA_FF_ERR_NO_VIDEO_STREAM;
    }

    AVStream *stream = fmt->streams[stream_idx];
    AVCodecParameters *par = stream->codecpar;
    if (!ocula_is_codec_allowed(par->codec_id, allowed_codec_mask)) {
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "video codec disabled by Cargo feature flag");
        return OCULA_FF_ERR_UNSUPPORTED_CODEC;
    }

    if (par->width <= 0 || par->height <= 0) {
        ocula_close_format(&fmt, &avio);
        return OCULA_FF_ERR_ZERO_DIM;
    }
    rc = ocula_validate_dims((uint32_t)par->width, (uint32_t)par->height, max_dim_limit, max_buf_bytes, NULL);
    if (rc != OCULA_FF_OK) {
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "video source dimensions exceed safety limits");
        return rc;
    }

    AVCodecContext *codec_ctx = avcodec_alloc_context3(codec);
    if (codec_ctx == NULL) {
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "failed to allocate AVCodecContext");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    int ret = avcodec_parameters_to_context(codec_ctx, par);
    if (ret < 0) {
        avcodec_free_context(&codec_ctx);
        ocula_close_format(&fmt, &avio);
        ocula_set_averr(err_buf, err_cap, "avcodec_parameters_to_context failed", ret);
        return OCULA_FF_ERR_DECODE_FAILED;
    }

    /* Enable frame-level threading for heavy codecs (e.g., ProRes / DNxHR / HEVC). */
    codec_ctx->thread_type = FF_THREAD_FRAME | FF_THREAD_SLICE;
    codec_ctx->thread_count = 0;

    ret = avcodec_open2(codec_ctx, codec, NULL);
    if (ret < 0) {
        avcodec_free_context(&codec_ctx);
        ocula_close_format(&fmt, &avio);
        ocula_set_averr(err_buf, err_cap, "avcodec_open2 failed", ret);
        return OCULA_FF_ERR_DECODE_FAILED;
    }

    AVPacket *pkt = av_packet_alloc();
    AVFrame *frame = av_frame_alloc();
    if (pkt == NULL || frame == NULL) {
        if (pkt != NULL) av_packet_free(&pkt);
        if (frame != NULL) av_frame_free(&frame);
        avcodec_free_context(&codec_ctx);
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "failed to allocate packet/frame");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    int64_t duration_us = -1;
    if (fmt->duration != AV_NOPTS_VALUE && fmt->duration > 0) {
        duration_us = fmt->duration;
    } else if (stream->duration != AV_NOPTS_VALUE && stream->duration > 0) {
        duration_us = av_rescale_q(stream->duration, stream->time_base, AV_TIME_BASE_Q);
    }

    int got_frame = 0;
    if (seek_percent > 0 && duration_us > 500000) {
        uint64_t pct = seek_percent > 100 ? 100 : seek_percent;
        int64_t target_us = (int64_t)(((uint64_t)duration_us * pct) / 100u);
        if (target_us > 3000000) {
            target_us = 3000000;
        }
        if (av_seek_frame(fmt, -1, target_us, AVSEEK_FLAG_BACKWARD) >= 0) {
            avcodec_flush_buffers(codec_ctx);
            got_frame = ocula_decode_one_frame(fmt, stream_idx, codec_ctx, pkt, frame, 1, &timeout);
        }
        if (!got_frame && !timeout.timed_out) {
            av_seek_frame(fmt, -1, 0, AVSEEK_FLAG_BACKWARD);
            avcodec_flush_buffers(codec_ctx);
        }
    }

    if (!got_frame && !timeout.timed_out) {
        got_frame = ocula_decode_one_frame(fmt, stream_idx, codec_ctx, pkt, frame, 0, &timeout);
    }

    if (timeout.timed_out) {
        av_packet_free(&pkt);
        av_frame_free(&frame);
        avcodec_free_context(&codec_ctx);
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "video thumbnail timed out");
        return OCULA_FF_ERR_TIMEOUT;
    }

    if (!got_frame || frame->width <= 0 || frame->height <= 0) {
        av_packet_free(&pkt);
        av_frame_free(&frame);
        avcodec_free_context(&codec_ctx);
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "failed to decode a representative video frame");
        return OCULA_FF_ERR_DECODE_FAILED;
    }

    uint32_t src_w = (uint32_t)frame->width;
    uint32_t src_h = (uint32_t)frame->height;
    uint32_t dst_w = src_w;
    uint32_t dst_h = src_h;

    if (max_edge > 0) {
        uint32_t max_src = src_w > src_h ? src_w : src_h;
        if (max_src > max_edge) {
            double scale = (double)max_edge / (double)max_src;
            dst_w = (uint32_t)((double)src_w * scale + 0.5);
            dst_h = (uint32_t)((double)src_h * scale + 0.5);
            if (dst_w == 0) dst_w = 1;
            if (dst_h == 0) dst_h = 1;
        }
    }

    size_t bgra_bytes = 0;
    rc = ocula_validate_dims(dst_w, dst_h, max_dim_limit, max_buf_bytes, &bgra_bytes);
    if (rc != OCULA_FF_OK) {
        av_packet_free(&pkt);
        av_frame_free(&frame);
        avcodec_free_context(&codec_ctx);
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "scaled thumbnail dimensions exceed safety limits");
        return rc;
    }

    uint8_t *bgra_buf = (uint8_t *)av_malloc(bgra_bytes);
    if (bgra_buf == NULL) {
        av_packet_free(&pkt);
        av_frame_free(&frame);
        avcodec_free_context(&codec_ctx);
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "failed to allocate BGRA8 thumbnail buffer");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    struct SwsContext *sws = sws_getContext(
        (int)src_w,
        (int)src_h,
        (enum AVPixelFormat)frame->format,
        (int)dst_w,
        (int)dst_h,
        AV_PIX_FMT_BGRA,
        SWS_BILINEAR,
        NULL,
        NULL,
        NULL
    );
    if (sws == NULL) {
        av_free(bgra_buf);
        av_packet_free(&pkt);
        av_frame_free(&frame);
        avcodec_free_context(&codec_ctx);
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "sws_getContext failed");
        return OCULA_FF_ERR_DECODE_FAILED;
    }

    uint8_t *dst_data[4] = { bgra_buf, NULL, NULL, NULL };
    int dst_linesize[4] = { (int)(dst_w * 4u), 0, 0, 0 };
    int scaled_h = sws_scale(
        sws,
        (const uint8_t *const *)frame->data,
        frame->linesize,
        0,
        (int)src_h,
        dst_data,
        dst_linesize
    );

    sws_freeContext(sws);
    av_packet_free(&pkt);
    av_frame_free(&frame);
    avcodec_free_context(&codec_ctx);
    ocula_close_format(&fmt, &avio);

    if (scaled_h <= 0) {
        av_free(bgra_buf);
        ocula_set_err(err_buf, err_cap, "sws_scale failed");
        return OCULA_FF_ERR_DECODE_FAILED;
    }

    out_frame->width = dst_w;
    out_frame->height = dst_h;
    out_frame->data = bgra_buf;
    out_frame->data_len = bgra_bytes;
    return OCULA_FF_OK;
}

int ocula_ff_decode_thumbnail_memory(
    const uint8_t *data,
    size_t len,
    uint32_t max_edge,
    uint32_t seek_percent,
    uint32_t allowed_codec_mask,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    OculaBgraFrame *out_frame,
    char *err_buf,
    size_t err_cap
) {
    ocula_init_ff_log();
    if (data == NULL || len == 0 || out_frame == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid thumbnail arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    OculaMemReader reader = { data, len, 0 };
    return ocula_decode_thumbnail_impl(
        &reader,
        ocula_avio_read,
        ocula_avio_seek,
        max_edge,
        seek_percent,
        allowed_codec_mask,
        max_dim_limit,
        max_buf_bytes,
        OCULA_DEFAULT_THUMB_TIMEOUT_MS,
        out_frame,
        err_buf,
        err_cap
    );
}

int ocula_ff_decode_thumbnail_stream(
    void *io_opaque,
    OculaStreamReadFn read_fn,
    OculaStreamSeekFn seek_fn,
    uint32_t max_edge,
    uint32_t seek_percent,
    uint32_t allowed_codec_mask,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    uint32_t timeout_ms,
    OculaBgraFrame *out_frame,
    char *err_buf,
    size_t err_cap
) {
    ocula_init_ff_log();
    if (read_fn == NULL || seek_fn == NULL || out_frame == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid stream thumbnail arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    OculaStreamBridge bridge = { io_opaque, read_fn, seek_fn, NULL, NULL };
    return ocula_decode_thumbnail_impl(
        &bridge,
        ocula_stream_avio_read,
        ocula_stream_avio_seek,
        max_edge,
        seek_percent,
        allowed_codec_mask,
        max_dim_limit,
        max_buf_bytes,
        timeout_ms > 0 ? timeout_ms : OCULA_DEFAULT_THUMB_TIMEOUT_MS,
        out_frame,
        err_buf,
        err_cap
    );
}

static int ocula_codec_supports_d3d11va(const AVCodec *codec) {
#if defined(_WIN32)
    if (codec == NULL) {
        return 0;
    }
    for (int i = 0;; i++) {
        const AVCodecHWConfig *cfg = avcodec_get_hw_config(codec, i);
        if (cfg == NULL) {
            break;
        }
        if ((cfg->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX) != 0 &&
            cfg->device_type == AV_HWDEVICE_TYPE_D3D11VA) {
            return 1;
        }
    }
#else
    (void)codec;
#endif
    return 0;
}

static enum AVPixelFormat ocula_get_d3d11va_format(
    AVCodecContext *ctx,
    const enum AVPixelFormat *pix_fmts
) {
    (void)ctx;
    if (pix_fmts == NULL) {
        return AV_PIX_FMT_NONE;
    }
#if defined(_WIN32)
    for (const enum AVPixelFormat *p = pix_fmts; *p != AV_PIX_FMT_NONE; p++) {
        if (*p == AV_PIX_FMT_D3D11) {
            return *p;
        }
    }
#endif
    return pix_fmts[0];
}

static int ocula_try_enable_d3d11va(
    AVCodecContext *codec_ctx,
    const AVCodec *codec,
    AVBufferRef **out_hw_dev
) {
#if defined(_WIN32)
    if (codec_ctx == NULL || codec == NULL || out_hw_dev == NULL) {
        return 0;
    }
    *out_hw_dev = NULL;
    if (!ocula_codec_supports_d3d11va(codec)) {
        return 0;
    }
    AVBufferRef *hw_dev = NULL;
    int ret = av_hwdevice_ctx_create(&hw_dev, AV_HWDEVICE_TYPE_D3D11VA, NULL, NULL, 0);
    if (ret < 0 || hw_dev == NULL) {
        if (hw_dev != NULL) {
            av_buffer_unref(&hw_dev);
        }
        return 0;
    }
    codec_ctx->hw_device_ctx = av_buffer_ref(hw_dev);
    if (codec_ctx->hw_device_ctx == NULL) {
        av_buffer_unref(&hw_dev);
        return 0;
    }
    codec_ctx->get_format = ocula_get_d3d11va_format;
    *out_hw_dev = hw_dev;
    return 1;
#else
    (void)codec_ctx;
    (void)codec;
    (void)out_hw_dev;
    return 0;
#endif
}

static int ocula_validate_nv12_dims(
    uint32_t width,
    uint32_t height,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    uint32_t *out_even_w,
    uint32_t *out_even_h,
    size_t *out_bytes
) {
    if (width == 0 || height == 0) {
        return OCULA_FF_ERR_ZERO_DIM;
    }
    uint32_t even_w = (width + 1u) & ~1u;
    uint32_t even_h = (height + 1u) & ~1u;
    if (even_w < 2u) even_w = 2u;
    if (even_h < 2u) even_h = 2u;
    if (even_w > max_dim_limit || even_h > max_dim_limit) {
        return OCULA_FF_ERR_DIM_EXCEEDED;
    }
    uint64_t pixels = (uint64_t)even_w * (uint64_t)even_h;
    if (pixels > max_buf_bytes / 3u * 2u) {
        return OCULA_FF_ERR_MEMORY_LIMIT;
    }
    uint64_t bytes = (pixels * 3u) / 2u;
    if (bytes > max_buf_bytes || bytes > (uint64_t)SIZE_MAX) {
        return OCULA_FF_ERR_MEMORY_LIMIT;
    }
    if (out_even_w != NULL) *out_even_w = even_w;
    if (out_even_h != NULL) *out_even_h = even_h;
    if (out_bytes != NULL) *out_bytes = (size_t)bytes;
    return OCULA_FF_OK;
}

static int ocula_frame_to_nv12(
    AVFrame *src_frame,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    int64_t pts_100ns,
    int64_t duration_100ns,
    OculaNv12Frame *out_frame,
    char *err_buf,
    size_t err_cap
) {
    if (src_frame == NULL || out_frame == NULL || src_frame->width <= 0 || src_frame->height <= 0) {
        ocula_set_err(err_buf, err_cap, "invalid decoded video frame");
        return OCULA_FF_ERR_DECODE_FAILED;
    }

    AVFrame *work_frame = src_frame;
    AVFrame *sw_frame = NULL;
    uint32_t used_hw = 0;

#if defined(_WIN32)
    if (src_frame->format == AV_PIX_FMT_D3D11) {
        sw_frame = av_frame_alloc();
        if (sw_frame == NULL) {
            ocula_set_err(err_buf, err_cap, "failed to allocate software transfer frame");
            return OCULA_FF_ERR_ALLOC_FAILED;
        }
        int tr = av_hwframe_transfer_data(sw_frame, src_frame, 0);
        if (tr < 0) {
            av_frame_free(&sw_frame);
            ocula_set_averr(err_buf, err_cap, "av_hwframe_transfer_data failed", tr);
            return OCULA_FF_ERR_DECODE_FAILED;
        }
        work_frame = sw_frame;
        used_hw = 1;
    }
#endif

    uint32_t dst_w = 0;
    uint32_t dst_h = 0;
    size_t nv12_bytes = 0;
    int rc = ocula_validate_nv12_dims(
        (uint32_t)work_frame->width,
        (uint32_t)work_frame->height,
        max_dim_limit,
        max_buf_bytes,
        &dst_w,
        &dst_h,
        &nv12_bytes
    );
    if (rc != OCULA_FF_OK) {
        if (sw_frame != NULL) av_frame_free(&sw_frame);
        ocula_set_err(err_buf, err_cap, "NV12 frame dimensions exceed safety limits");
        return rc;
    }

    uint8_t *nv12_buf = (uint8_t *)av_malloc(nv12_bytes);
    if (nv12_buf == NULL) {
        if (sw_frame != NULL) av_frame_free(&sw_frame);
        ocula_set_err(err_buf, err_cap, "failed to allocate NV12 buffer");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    struct SwsContext *sws = sws_getContext(
        work_frame->width,
        work_frame->height,
        (enum AVPixelFormat)work_frame->format,
        (int)dst_w,
        (int)dst_h,
        AV_PIX_FMT_NV12,
        SWS_BILINEAR,
        NULL,
        NULL,
        NULL
    );
    if (sws == NULL) {
        av_free(nv12_buf);
        if (sw_frame != NULL) av_frame_free(&sw_frame);
        ocula_set_err(err_buf, err_cap, "sws_getContext (NV12) failed");
        return OCULA_FF_ERR_DECODE_FAILED;
    }

    uint8_t *dst_data[4] = { nv12_buf, nv12_buf + ((size_t)dst_w * (size_t)dst_h), NULL, NULL };
    int dst_linesize[4] = { (int)dst_w, (int)dst_w, 0, 0 };
    int scaled_h = sws_scale(
        sws,
        (const uint8_t *const *)work_frame->data,
        work_frame->linesize,
        0,
        work_frame->height,
        dst_data,
        dst_linesize
    );

    sws_freeContext(sws);
    if (sw_frame != NULL) av_frame_free(&sw_frame);

    if (scaled_h <= 0) {
        av_free(nv12_buf);
        ocula_set_err(err_buf, err_cap, "sws_scale (NV12) failed");
        return OCULA_FF_ERR_DECODE_FAILED;
    }

    memset(out_frame, 0, sizeof(*out_frame));
    out_frame->width = dst_w;
    out_frame->height = dst_h;
    out_frame->pts_100ns = pts_100ns;
    out_frame->duration_100ns = duration_100ns;
    out_frame->is_keyframe = (src_frame->flags & AV_FRAME_FLAG_KEY) != 0 ? 1u : 0u;
    out_frame->hw_accelerated = used_hw;
    out_frame->data = nv12_buf;
    out_frame->data_len = nv12_bytes;
    return OCULA_FF_OK;
}

static int ocula_open_codec_with_fallback(
    const AVCodec *codec,
    const AVCodecParameters *par,
    int enable_hw,
    AVCodecContext **out_ctx,
    AVBufferRef **out_hw_dev,
    int *out_hw_enabled,
    char *err_buf,
    size_t err_cap
) {
    *out_ctx = NULL;
    *out_hw_dev = NULL;
    *out_hw_enabled = 0;

    int attempt_hw = enable_hw ? 1 : 0;
    while (1) {
        AVCodecContext *ctx = avcodec_alloc_context3(codec);
        if (ctx == NULL) {
            ocula_set_err(err_buf, err_cap, "failed to allocate AVCodecContext");
            return OCULA_FF_ERR_ALLOC_FAILED;
        }
        int ret = avcodec_parameters_to_context(ctx, par);
        if (ret < 0) {
            avcodec_free_context(&ctx);
            ocula_set_averr(err_buf, err_cap, "avcodec_parameters_to_context failed", ret);
            return OCULA_FF_ERR_DECODE_FAILED;
        }
        ctx->thread_type = FF_THREAD_FRAME | FF_THREAD_SLICE;
        ctx->thread_count = 0;

        AVBufferRef *hw_dev = NULL;
        int hw_on = 0;
        if (attempt_hw) {
            hw_on = ocula_try_enable_d3d11va(ctx, codec, &hw_dev);
        }

        ret = avcodec_open2(ctx, codec, NULL);
        if (ret >= 0) {
            *out_ctx = ctx;
            *out_hw_dev = hw_dev;
            *out_hw_enabled = hw_on;
            return OCULA_FF_OK;
        }

        avcodec_free_context(&ctx);
        if (hw_dev != NULL) {
            av_buffer_unref(&hw_dev);
        }
        if (hw_on) {
            /* Clean automatic fallback to multithreaded software decode. */
            attempt_hw = 0;
            continue;
        }
        ocula_set_averr(err_buf, err_cap, "avcodec_open2 failed", ret);
        return OCULA_FF_ERR_DECODE_FAILED;
    }
}

static void ocula_fill_probe(
    const AVFormatContext *fmt,
    const AVStream *stream,
    OculaVideoProbe *out_info
) {
    memset(out_info, 0, sizeof(*out_info));
    out_info->duration_us = -1;
    out_info->bit_rate = -1;

    const AVCodecParameters *par = stream->codecpar;
    out_info->width = (uint32_t)par->width;
    out_info->height = (uint32_t)par->height;

    if (fmt->duration != AV_NOPTS_VALUE && fmt->duration > 0) {
        out_info->duration_us = fmt->duration;
    } else if (stream->duration != AV_NOPTS_VALUE && stream->duration > 0) {
        out_info->duration_us = av_rescale_q(stream->duration, stream->time_base, AV_TIME_BASE_Q);
    }

    AVRational fr = stream->avg_frame_rate;
    if (fr.num <= 0 || fr.den <= 0) {
        fr = stream->r_frame_rate;
    }
    if (fr.num > 0 && fr.den > 0) {
        out_info->fps_num = (uint32_t)fr.num;
        out_info->fps_den = (uint32_t)fr.den;
    }

    if (par->bit_rate > 0) {
        out_info->bit_rate = par->bit_rate;
    } else if (fmt->bit_rate > 0) {
        out_info->bit_rate = fmt->bit_rate;
    }

    out_info->codec_id = ocula_map_codec_kind(par->codec_id);
    ocula_copy_cstr(out_info->codec_name, sizeof(out_info->codec_name), avcodec_get_name(par->codec_id));
    if (fmt->iformat != NULL) {
        ocula_copy_cstr(out_info->container_name, sizeof(out_info->container_name), fmt->iformat->name);
    }
}

static int64_t ocula_rescale_to_100ns(int64_t ts, AVRational time_base) {
    AVRational dst_tb = { 1, 10000000 };
    return av_rescale_q(ts, time_base, dst_tb);
}

void ocula_ff_session_close(OculaVideoSession *session) {
    if (session == NULL) {
        return;
    }
    if (session->pkt != NULL) {
        av_packet_free(&session->pkt);
    }
    if (session->frame != NULL) {
        av_frame_free(&session->frame);
    }
    if (session->codec_ctx != NULL) {
        avcodec_free_context(&session->codec_ctx);
    }
    if (session->hw_dev != NULL) {
        av_buffer_unref(&session->hw_dev);
    }
    /* Close FFmpeg format/AVIO before releasing the underlying Rust stream bridge. */
    ocula_close_format(&session->fmt, &session->avio);
    if (session->uses_stream && session->stream.drop_fn != NULL && session->stream.opaque != NULL) {
        session->stream.drop_fn(session->stream.opaque);
        session->stream.opaque = NULL;
    }
    if (session->buf != NULL) {
        av_free(session->buf);
    }
    free(session);
}

static int ocula_session_finish_open(
    OculaVideoSession *s,
    uint32_t allowed_codec_mask,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    int enable_hw,
    uint32_t open_timeout_ms,
    OculaVideoProbe *out_info,
    uint32_t *out_hw_enabled,
    char *err_buf,
    size_t err_cap
) {
    ocula_timeout_arm(&s->timeout, open_timeout_ms);

    void *io_opaque = s->uses_stream ? (void *)&s->stream : (void *)&s->reader;
    int (*read_cb)(void *, uint8_t *, int) = s->uses_stream ? ocula_stream_avio_read : ocula_avio_read;
    int64_t (*seek_cb)(void *, int64_t, int) = s->uses_stream ? ocula_stream_avio_seek : ocula_avio_seek;

    int rc = ocula_open_format_custom(
        io_opaque,
        read_cb,
        seek_cb,
        &s->timeout,
        &s->fmt,
        &s->avio,
        err_buf,
        err_cap
    );
    if (rc != OCULA_FF_OK) {
        return rc;
    }

    const AVCodec *codec = NULL;
    int stream_idx = av_find_best_stream(s->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, &codec, 0);
    if (stream_idx < 0 || codec == NULL) {
        if (s->timeout.timed_out) {
            ocula_set_err(err_buf, err_cap, "video session open timed out");
            return OCULA_FF_ERR_TIMEOUT;
        }
        ocula_set_err(err_buf, err_cap, "no decodable video stream found");
        return OCULA_FF_ERR_NO_VIDEO_STREAM;
    }
    s->stream_idx = stream_idx;
    s->codec = codec;

    AVStream *stream = s->fmt->streams[stream_idx];
    AVCodecParameters *par = stream->codecpar;
    if (!ocula_is_codec_allowed(par->codec_id, allowed_codec_mask)) {
        ocula_set_err(err_buf, err_cap, "video codec disabled by Cargo feature flag");
        return OCULA_FF_ERR_UNSUPPORTED_CODEC;
    }
    if (par->width <= 0 || par->height <= 0) {
        ocula_set_err(err_buf, err_cap, "video stream reported zero dimensions");
        return OCULA_FF_ERR_ZERO_DIM;
    }
    rc = ocula_validate_nv12_dims(
        (uint32_t)par->width,
        (uint32_t)par->height,
        max_dim_limit,
        max_buf_bytes,
        NULL,
        NULL,
        NULL
    );
    if (rc != OCULA_FF_OK) {
        ocula_set_err(err_buf, err_cap, "video source dimensions exceed safety limits");
        return rc;
    }

    rc = ocula_open_codec_with_fallback(
        codec,
        par,
        enable_hw,
        &s->codec_ctx,
        &s->hw_dev,
        &s->hw_enabled,
        err_buf,
        err_cap
    );
    if (rc != OCULA_FF_OK) {
        return rc;
    }

    s->pkt = av_packet_alloc();
    s->frame = av_frame_alloc();
    if (s->pkt == NULL || s->frame == NULL) {
        ocula_set_err(err_buf, err_cap, "failed to allocate session packet/frame");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    ocula_fill_probe(s->fmt, stream, out_info);
    if (out_info->fps_num > 0 && out_info->fps_den > 0) {
        int64_t dur = (10000000LL * (int64_t)out_info->fps_den) / (int64_t)out_info->fps_num;
        if (dur > 0) {
            s->default_frame_dur_100ns = dur;
        }
    }
    if (out_hw_enabled != NULL) {
        *out_hw_enabled = s->hw_enabled ? 1u : 0u;
    }
    /* Clear open deadline so long playback sessions are never aborted. */
    ocula_timeout_clear(&s->timeout);
    return OCULA_FF_OK;
}

int ocula_ff_session_open(
    const uint8_t *data,
    size_t len,
    uint32_t allowed_codec_mask,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    int enable_hw,
    OculaVideoSession **out_session,
    OculaVideoProbe *out_info,
    uint32_t *out_hw_enabled,
    char *err_buf,
    size_t err_cap
) {
    ocula_init_ff_log();
    if (data == NULL || len == 0 || out_session == NULL || out_info == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid session open arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    *out_session = NULL;
    if (out_hw_enabled != NULL) {
        *out_hw_enabled = 0;
    }
    if ((uint64_t)len > max_buf_bytes) {
        ocula_set_err(err_buf, err_cap, "video stream exceeds memory safety limit");
        return OCULA_FF_ERR_MEMORY_LIMIT;
    }

    OculaVideoSession *s = (OculaVideoSession *)calloc(1, sizeof(OculaVideoSession));
    if (s == NULL) {
        ocula_set_err(err_buf, err_cap, "failed to allocate video session");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }
    s->max_dim_limit = max_dim_limit;
    s->max_buf_bytes = max_buf_bytes;
    s->last_pts_100ns = -1;
    s->default_frame_dur_100ns = 333333; /* ~30 fps default fallback */

    s->buf = (uint8_t *)av_malloc(len);
    if (s->buf == NULL) {
        ocula_ff_session_close(s);
        ocula_set_err(err_buf, err_cap, "failed to allocate session buffer copy");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }
    memcpy(s->buf, data, len);
    s->buf_len = len;
    s->reader.data = s->buf;
    s->reader.len = len;
    s->reader.pos = 0;

    int rc = ocula_session_finish_open(
        s,
        allowed_codec_mask,
        max_dim_limit,
        max_buf_bytes,
        enable_hw,
        OCULA_DEFAULT_OPEN_TIMEOUT_MS,
        out_info,
        out_hw_enabled,
        err_buf,
        err_cap
    );
    if (rc != OCULA_FF_OK) {
        ocula_ff_session_close(s);
        return rc;
    }
    *out_session = s;
    return OCULA_FF_OK;
}

int ocula_ff_session_open_stream(
    void *io_opaque,
    OculaStreamReadFn read_fn,
    OculaStreamSeekFn seek_fn,
    OculaStreamDropFn drop_fn,
    uint32_t allowed_codec_mask,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    int enable_hw,
    uint32_t open_timeout_ms,
    OculaVideoSession **out_session,
    OculaVideoProbe *out_info,
    uint32_t *out_hw_enabled,
    char *err_buf,
    size_t err_cap
) {
    ocula_init_ff_log();
    if (read_fn == NULL || seek_fn == NULL || out_session == NULL || out_info == NULL) {
        if (drop_fn != NULL && io_opaque != NULL) {
            drop_fn(io_opaque);
        }
        ocula_set_err(err_buf, err_cap, "invalid stream session open arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    *out_session = NULL;
    if (out_hw_enabled != NULL) {
        *out_hw_enabled = 0;
    }

    OculaVideoSession *s = (OculaVideoSession *)calloc(1, sizeof(OculaVideoSession));
    if (s == NULL) {
        if (drop_fn != NULL && io_opaque != NULL) {
            drop_fn(io_opaque);
        }
        ocula_set_err(err_buf, err_cap, "failed to allocate streaming video session");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }
    s->uses_stream = 1;
    s->stream.opaque = io_opaque;
    s->stream.read_fn = read_fn;
    s->stream.seek_fn = seek_fn;
    s->stream.drop_fn = drop_fn;
    s->stream.timeout = &s->timeout;
    s->max_dim_limit = max_dim_limit;
    s->max_buf_bytes = max_buf_bytes;
    s->last_pts_100ns = -1;
    s->default_frame_dur_100ns = 333333;

    int rc = ocula_session_finish_open(
        s,
        allowed_codec_mask,
        max_dim_limit,
        max_buf_bytes,
        enable_hw,
        open_timeout_ms > 0 ? open_timeout_ms : OCULA_DEFAULT_OPEN_TIMEOUT_MS,
        out_info,
        out_hw_enabled,
        err_buf,
        err_cap
    );
    if (rc != OCULA_FF_OK) {
        ocula_ff_session_close(s);
        return rc;
    }
    *out_session = s;
    return OCULA_FF_OK;
}

int ocula_ff_session_seek(
    OculaVideoSession *session,
    int64_t target_100ns,
    char *err_buf,
    size_t err_cap
) {
    if (session == NULL || session->fmt == NULL || session->codec_ctx == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid seek session");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    if (target_100ns < 0) {
        target_100ns = 0;
    }
    ocula_timeout_arm(&session->timeout, OCULA_DEFAULT_OP_TIMEOUT_MS);
    int64_t target_us = target_100ns / 10;
    int ret = av_seek_frame(session->fmt, -1, target_us, AVSEEK_FLAG_BACKWARD);
    if (ret < 0 && !session->timeout.timed_out) {
        AVStream *stream = session->fmt->streams[session->stream_idx];
        int64_t stream_ts = av_rescale_q(target_us, AV_TIME_BASE_Q, stream->time_base);
        ret = av_seek_frame(session->fmt, session->stream_idx, stream_ts, AVSEEK_FLAG_BACKWARD);
    }
    if (ret < 0 && !session->timeout.timed_out) {
        ret = av_seek_frame(session->fmt, -1, 0, AVSEEK_FLAG_BACKWARD);
    }
    int timed_out = session->timeout.timed_out || ret == AVERROR_EXIT;
    ocula_timeout_clear(&session->timeout);
    if (ret < 0) {
        if (timed_out) {
            ocula_set_err(err_buf, err_cap, "video seek timed out");
            return OCULA_FF_ERR_TIMEOUT;
        }
        ocula_set_averr(err_buf, err_cap, "av_seek_frame failed", ret);
        return OCULA_FF_ERR_DECODE_FAILED;
    }
    avcodec_flush_buffers(session->codec_ctx);
    session->flushing = 0;
    session->eof = 0;
    session->last_pts_100ns = target_100ns - session->default_frame_dur_100ns;
    return OCULA_FF_OK;
}

static int ocula_session_fallback_to_software(
    OculaVideoSession *session,
    char *err_buf,
    size_t err_cap
) {
    if (session->codec_ctx != NULL) {
        avcodec_free_context(&session->codec_ctx);
    }
    if (session->hw_dev != NULL) {
        av_buffer_unref(&session->hw_dev);
    }
    session->hw_enabled = 0;

    AVStream *stream = session->fmt->streams[session->stream_idx];
    int rc = ocula_open_codec_with_fallback(
        session->codec,
        stream->codecpar,
        0,
        &session->codec_ctx,
        &session->hw_dev,
        &session->hw_enabled,
        err_buf,
        err_cap
    );
    if (rc != OCULA_FF_OK) {
        return rc;
    }
    av_seek_frame(session->fmt, -1, 0, AVSEEK_FLAG_BACKWARD);
    avcodec_flush_buffers(session->codec_ctx);
    session->flushing = 0;
    session->eof = 0;
    return OCULA_FF_OK;
}

int ocula_ff_session_read_nv12(
    OculaVideoSession *session,
    OculaNv12Frame *out_frame,
    char *err_buf,
    size_t err_cap
) {
    if (session == NULL || out_frame == NULL || session->fmt == NULL || session->codec_ctx == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid session read arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    memset(out_frame, 0, sizeof(*out_frame));
    if (session->eof) {
        return OCULA_FF_EOF;
    }

    int packets_read = 0;
    int hw_retried = 0;
    AVStream *stream = session->fmt->streams[session->stream_idx];
    ocula_timeout_arm(&session->timeout, OCULA_DEFAULT_OP_TIMEOUT_MS);

    while (1) {
        if (ocula_interrupt_cb(&session->timeout)) {
            ocula_timeout_clear(&session->timeout);
            ocula_set_err(err_buf, err_cap, "video frame decode timed out");
            return OCULA_FF_ERR_TIMEOUT;
        }
        int recv_ret = avcodec_receive_frame(session->codec_ctx, session->frame);
        if (recv_ret == 0) {
            ocula_timeout_clear(&session->timeout);
            int64_t pts_100ns = 0;
            int64_t raw_ts = session->frame->best_effort_timestamp;
            if (raw_ts == AV_NOPTS_VALUE) {
                raw_ts = session->frame->pts;
            }
            if (raw_ts != AV_NOPTS_VALUE) {
                pts_100ns = ocula_rescale_to_100ns(raw_ts, stream->time_base);
            } else {
                pts_100ns = session->last_pts_100ns + session->default_frame_dur_100ns;
                if (pts_100ns < 0) pts_100ns = 0;
            }
            session->last_pts_100ns = pts_100ns;

            int64_t dur_100ns = session->default_frame_dur_100ns;
            if (session->frame->duration > 0) {
                int64_t scaled = ocula_rescale_to_100ns(session->frame->duration, stream->time_base);
                if (scaled > 0) dur_100ns = scaled;
            }

            int conv_rc = ocula_frame_to_nv12(
                session->frame,
                session->max_dim_limit,
                session->max_buf_bytes,
                pts_100ns,
                dur_100ns,
                out_frame,
                err_buf,
                err_cap
            );
            av_frame_unref(session->frame);
            if (conv_rc != OCULA_FF_OK) {
                if (session->hw_enabled && !session->received_any_frame && !hw_retried) {
                    hw_retried = 1;
                    if (ocula_session_fallback_to_software(session, err_buf, err_cap) == OCULA_FF_OK) {
                        ocula_timeout_arm(&session->timeout, OCULA_DEFAULT_OP_TIMEOUT_MS);
                        continue;
                    }
                }
                return conv_rc;
            }
            session->received_any_frame = 1;
            return OCULA_FF_OK;
        }
        if (recv_ret == AVERROR_EOF) {
            ocula_timeout_clear(&session->timeout);
            session->eof = 1;
            return OCULA_FF_EOF;
        }
        if (recv_ret != AVERROR(EAGAIN)) {
            if (session->hw_enabled && !session->received_any_frame && !hw_retried) {
                hw_retried = 1;
                if (ocula_session_fallback_to_software(session, err_buf, err_cap) == OCULA_FF_OK) {
                    ocula_timeout_arm(&session->timeout, OCULA_DEFAULT_OP_TIMEOUT_MS);
                    continue;
                }
            }
            ocula_timeout_clear(&session->timeout);
            ocula_set_averr(err_buf, err_cap, "avcodec_receive_frame failed", recv_ret);
            return OCULA_FF_ERR_DECODE_FAILED;
        }

        if (session->flushing) {
            ocula_timeout_clear(&session->timeout);
            session->eof = 1;
            return OCULA_FF_EOF;
        }

        if (packets_read >= OCULA_MAX_PACKETS_PER_PASS) {
            ocula_timeout_clear(&session->timeout);
            ocula_set_err(err_buf, err_cap, "exceeded max packets without producing a frame");
            return OCULA_FF_ERR_DECODE_FAILED;
        }

        int read_ret = av_read_frame(session->fmt, session->pkt);
        if (read_ret < 0) {
            if (session->timeout.timed_out || read_ret == AVERROR_EXIT) {
                ocula_timeout_clear(&session->timeout);
                ocula_set_err(err_buf, err_cap, "video frame read timed out");
                return OCULA_FF_ERR_TIMEOUT;
            }
            session->flushing = 1;
            avcodec_send_packet(session->codec_ctx, NULL);
            continue;
        }
        if (session->pkt->stream_index != session->stream_idx) {
            av_packet_unref(session->pkt);
            continue;
        }
        packets_read++;
        int send_ret = avcodec_send_packet(session->codec_ctx, session->pkt);
        av_packet_unref(session->pkt);
        if (send_ret < 0 && send_ret != AVERROR(EAGAIN)) {
            if (session->hw_enabled && !session->received_any_frame && !hw_retried) {
                hw_retried = 1;
                if (ocula_session_fallback_to_software(session, err_buf, err_cap) == OCULA_FF_OK) {
                    continue;
                }
            }
            /* Skip corrupt packet and continue trying subsequent packets. */
        }
    }
}

void ocula_ff_pktdec_close(OculaPacketDecoder *dec) {
    if (dec == NULL) {
        return;
    }
    if (dec->pkt != NULL) {
        av_packet_free(&dec->pkt);
    }
    if (dec->frame != NULL) {
        av_frame_free(&dec->frame);
    }
    if (dec->codec_ctx != NULL) {
        avcodec_free_context(&dec->codec_ctx);
    }
    if (dec->hw_dev != NULL) {
        av_buffer_unref(&dec->hw_dev);
    }
    if (dec->extradata != NULL) {
        av_free(dec->extradata);
    }
    free(dec);
}

static int ocula_pktdec_open_ctx(
    OculaPacketDecoder *dec,
    int enable_hw,
    char *err_buf,
    size_t err_cap
) {
    int attempt_hw = enable_hw ? 1 : 0;
    while (1) {
        AVCodecContext *ctx = avcodec_alloc_context3(dec->codec);
        if (ctx == NULL) {
            ocula_set_err(err_buf, err_cap, "failed to allocate MFT AVCodecContext");
            return OCULA_FF_ERR_ALLOC_FAILED;
        }
        ctx->width = (int)dec->width;
        ctx->height = (int)dec->height;
        ctx->thread_type = FF_THREAD_FRAME | FF_THREAD_SLICE;
        ctx->thread_count = 0;

        if (dec->extradata != NULL && dec->extradata_len > 0) {
            uint8_t *ed = (uint8_t *)av_mallocz(dec->extradata_len + AV_INPUT_BUFFER_PADDING_SIZE);
            if (ed == NULL) {
                avcodec_free_context(&ctx);
                ocula_set_err(err_buf, err_cap, "failed to allocate codec extradata");
                return OCULA_FF_ERR_ALLOC_FAILED;
            }
            memcpy(ed, dec->extradata, dec->extradata_len);
            ctx->extradata = ed;
            ctx->extradata_size = (int)dec->extradata_len;
        }

        AVBufferRef *hw_dev = NULL;
        int hw_on = 0;
        if (attempt_hw) {
            hw_on = ocula_try_enable_d3d11va(ctx, dec->codec, &hw_dev);
        }

        int ret = avcodec_open2(ctx, dec->codec, NULL);
        if (ret >= 0) {
            dec->codec_ctx = ctx;
            dec->hw_dev = hw_dev;
            dec->hw_enabled = hw_on;
            return OCULA_FF_OK;
        }

        avcodec_free_context(&ctx);
        if (hw_dev != NULL) {
            av_buffer_unref(&hw_dev);
        }
        if (hw_on) {
            attempt_hw = 0;
            continue;
        }
        ocula_set_averr(err_buf, err_cap, "MFT avcodec_open2 failed", ret);
        return OCULA_FF_ERR_DECODE_FAILED;
    }
}

int ocula_ff_pktdec_open(
    uint32_t codec_kind,
    uint32_t width,
    uint32_t height,
    const uint8_t *extradata,
    size_t extradata_len,
    uint32_t allowed_codec_mask,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    int enable_hw,
    OculaPacketDecoder **out_dec,
    uint32_t *out_hw_enabled,
    char *err_buf,
    size_t err_cap
) {
    ocula_init_ff_log();
    if (out_dec == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid packet decoder arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    *out_dec = NULL;
    if (out_hw_enabled != NULL) {
        *out_hw_enabled = 0;
    }

    enum AVCodecID codec_id = ocula_codec_kind_to_avcodec(codec_kind);
    if (codec_id == AV_CODEC_ID_NONE) {
        ocula_set_err(err_buf, err_cap, "unsupported MFT video codec");
        return OCULA_FF_ERR_UNSUPPORTED_CODEC;
    }
    if (!ocula_is_codec_allowed(codec_id, allowed_codec_mask)) {
        ocula_set_err(err_buf, err_cap, "video codec disabled by Cargo feature flag");
        return OCULA_FF_ERR_UNSUPPORTED_CODEC;
    }

    const AVCodec *codec = avcodec_find_decoder(codec_id);
    if (codec == NULL) {
        ocula_set_err(err_buf, err_cap, "FFmpeg decoder not found for codec");
        return OCULA_FF_ERR_UNSUPPORTED_CODEC;
    }

    if (width > 0 && height > 0) {
        int rc = ocula_validate_nv12_dims(width, height, max_dim_limit, max_buf_bytes, NULL, NULL, NULL);
        if (rc != OCULA_FF_OK) {
            ocula_set_err(err_buf, err_cap, "MFT video dimensions exceed safety limits");
            return rc;
        }
    }
    if (extradata_len > (size_t)INT_MAX / 2u || (uint64_t)extradata_len > max_buf_bytes) {
        ocula_set_err(err_buf, err_cap, "MFT extradata exceeds safety limit");
        return OCULA_FF_ERR_MEMORY_LIMIT;
    }

    OculaPacketDecoder *dec = (OculaPacketDecoder *)calloc(1, sizeof(OculaPacketDecoder));
    if (dec == NULL) {
        ocula_set_err(err_buf, err_cap, "failed to allocate OculaPacketDecoder");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }
    dec->codec = codec;
    dec->codec_id = codec_id;
    dec->width = width;
    dec->height = height;
    dec->max_dim_limit = max_dim_limit;
    dec->max_buf_bytes = max_buf_bytes;

    if (extradata != NULL && extradata_len > 0) {
        dec->extradata = (uint8_t *)av_malloc(extradata_len);
        if (dec->extradata == NULL) {
            ocula_ff_pktdec_close(dec);
            ocula_set_err(err_buf, err_cap, "failed to copy extradata");
            return OCULA_FF_ERR_ALLOC_FAILED;
        }
        memcpy(dec->extradata, extradata, extradata_len);
        dec->extradata_len = extradata_len;
    }

    int rc = ocula_pktdec_open_ctx(dec, enable_hw, err_buf, err_cap);
    if (rc != OCULA_FF_OK) {
        ocula_ff_pktdec_close(dec);
        return rc;
    }

    dec->pkt = av_packet_alloc();
    dec->frame = av_frame_alloc();
    if (dec->pkt == NULL || dec->frame == NULL) {
        ocula_ff_pktdec_close(dec);
        ocula_set_err(err_buf, err_cap, "failed to allocate MFT packet/frame");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    if (out_hw_enabled != NULL) {
        *out_hw_enabled = dec->hw_enabled ? 1u : 0u;
    }
    *out_dec = dec;
    return OCULA_FF_OK;
}

int ocula_ff_pktdec_send(
    OculaPacketDecoder *dec,
    const uint8_t *data,
    size_t len,
    int64_t pts_100ns,
    int64_t duration_100ns,
    uint32_t is_keyframe,
    char *err_buf,
    size_t err_cap
) {
    if (dec == NULL || dec->codec_ctx == NULL || dec->pkt == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid packet decoder");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    if (data == NULL && len == 0) {
        int ret = avcodec_send_packet(dec->codec_ctx, NULL);
        if (ret == AVERROR(EAGAIN)) {
            return OCULA_FF_AGAIN;
        }
        if (ret == AVERROR_EOF) {
            return OCULA_FF_EOF;
        }
        if (ret < 0) {
            ocula_set_averr(err_buf, err_cap, "MFT drain send failed", ret);
            return OCULA_FF_ERR_DECODE_FAILED;
        }
        return OCULA_FF_OK;
    }
    if (data == NULL || len == 0 || len > (size_t)INT_MAX / 2u || (uint64_t)len > dec->max_buf_bytes) {
        ocula_set_err(err_buf, err_cap, "invalid compressed video packet size");
        return OCULA_FF_ERR_INVALID_ARG;
    }

    av_packet_unref(dec->pkt);
    int ret = av_new_packet(dec->pkt, (int)len);
    if (ret < 0) {
        ocula_set_averr(err_buf, err_cap, "av_new_packet failed", ret);
        return OCULA_FF_ERR_ALLOC_FAILED;
    }
    memcpy(dec->pkt->data, data, len);
    dec->pkt->pts = pts_100ns;
    dec->pkt->dts = pts_100ns;
    dec->pkt->duration = duration_100ns;
    dec->pkt->flags = is_keyframe ? AV_PKT_FLAG_KEY : 0;

    ret = avcodec_send_packet(dec->codec_ctx, dec->pkt);
    av_packet_unref(dec->pkt);
    if (ret == AVERROR(EAGAIN)) {
        return OCULA_FF_AGAIN;
    }
    if (ret == AVERROR_EOF) {
        return OCULA_FF_EOF;
    }
    if (ret < 0) {
        ocula_set_averr(err_buf, err_cap, "MFT avcodec_send_packet failed", ret);
        return OCULA_FF_ERR_DECODE_FAILED;
    }
    return OCULA_FF_OK;
}

int ocula_ff_pktdec_receive_nv12(
    OculaPacketDecoder *dec,
    OculaNv12Frame *out_frame,
    char *err_buf,
    size_t err_cap
) {
    if (dec == NULL || dec->codec_ctx == NULL || dec->frame == NULL || out_frame == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid packet decoder receive arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    memset(out_frame, 0, sizeof(*out_frame));

    int ret = avcodec_receive_frame(dec->codec_ctx, dec->frame);
    if (ret == AVERROR(EAGAIN)) {
        return OCULA_FF_AGAIN;
    }
    if (ret == AVERROR_EOF) {
        return OCULA_FF_EOF;
    }
    if (ret < 0) {
        ocula_set_averr(err_buf, err_cap, "MFT avcodec_receive_frame failed", ret);
        return OCULA_FF_ERR_DECODE_FAILED;
    }

    int64_t pts_100ns = dec->frame->best_effort_timestamp;
    if (pts_100ns == AV_NOPTS_VALUE) {
        pts_100ns = dec->frame->pts;
    }
    if (pts_100ns == AV_NOPTS_VALUE) {
        pts_100ns = 0;
    }
    int64_t dur_100ns = dec->frame->duration > 0 ? dec->frame->duration : 333333;

    int rc = ocula_frame_to_nv12(
        dec->frame,
        dec->max_dim_limit,
        dec->max_buf_bytes,
        pts_100ns,
        dur_100ns,
        out_frame,
        err_buf,
        err_cap
    );
    av_frame_unref(dec->frame);
    if (rc == OCULA_FF_OK) {
        dec->received_any_frame = 1;
    }
    return rc;
}

void ocula_ff_pktdec_flush(OculaPacketDecoder *dec) {
    if (dec != NULL && dec->codec_ctx != NULL) {
        avcodec_flush_buffers(dec->codec_ctx);
    }
}

void ocula_ff_free_demux(
    uint8_t *extradata,
    OculaDemuxPacket *packets,
    size_t packet_count
) {
    if (extradata != NULL) {
        av_free(extradata);
    }
    if (packets != NULL) {
        for (size_t i = 0; i < packet_count; i++) {
            if (packets[i].data != NULL) {
                av_free(packets[i].data);
            }
        }
        free(packets);
    }
}

int ocula_ff_demux_packets_memory(
    const uint8_t *data,
    size_t len,
    uint32_t max_packets,
    uint32_t allowed_codec_mask,
    uint32_t max_dim_limit,
    uint64_t max_buf_bytes,
    OculaVideoProbe *out_info,
    uint8_t **out_extradata,
    size_t *out_extradata_len,
    OculaDemuxPacket **out_packets,
    size_t *out_packet_count,
    char *err_buf,
    size_t err_cap
) {
    ocula_init_ff_log();
    if (data == NULL || len == 0 || max_packets == 0 || out_info == NULL ||
        out_extradata == NULL || out_extradata_len == NULL ||
        out_packets == NULL || out_packet_count == NULL) {
        ocula_set_err(err_buf, err_cap, "invalid demux arguments");
        return OCULA_FF_ERR_INVALID_ARG;
    }
    if ((uint64_t)len > max_buf_bytes) {
        ocula_set_err(err_buf, err_cap, "video demux input exceeds memory limit");
        return OCULA_FF_ERR_MEMORY_LIMIT;
    }
    *out_extradata = NULL;
    *out_extradata_len = 0;
    *out_packets = NULL;
    *out_packet_count = 0;

    OculaMemReader reader = { data, len, 0 };
    AVFormatContext *fmt = NULL;
    AVIOContext *avio = NULL;
    int rc = ocula_open_format(&reader, &fmt, &avio, err_buf, err_cap);
    if (rc != OCULA_FF_OK) {
        return rc;
    }

    int stream_idx = av_find_best_stream(fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (stream_idx < 0) {
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "no video stream found to demux");
        return OCULA_FF_ERR_NO_VIDEO_STREAM;
    }

    AVStream *stream = fmt->streams[stream_idx];
    AVCodecParameters *par = stream->codecpar;
    if (!ocula_is_codec_allowed(par->codec_id, allowed_codec_mask)) {
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "video codec disabled by Cargo feature flag");
        return OCULA_FF_ERR_UNSUPPORTED_CODEC;
    }
    if (par->width <= 0 || par->height <= 0) {
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "video stream reported zero dimensions");
        return OCULA_FF_ERR_ZERO_DIM;
    }
    rc = ocula_validate_nv12_dims(
        (uint32_t)par->width,
        (uint32_t)par->height,
        max_dim_limit,
        max_buf_bytes,
        NULL,
        NULL,
        NULL
    );
    if (rc != OCULA_FF_OK) {
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "demux video dimensions exceed safety limits");
        return rc;
    }

    ocula_fill_probe(fmt, stream, out_info);

    uint8_t *extradata_copy = NULL;
    size_t extradata_len = 0;
    if (par->extradata != NULL && par->extradata_size > 0) {
        extradata_len = (size_t)par->extradata_size;
        if ((uint64_t)extradata_len > max_buf_bytes) {
            ocula_close_format(&fmt, &avio);
            ocula_set_err(err_buf, err_cap, "demux extradata exceeds memory limit");
            return OCULA_FF_ERR_MEMORY_LIMIT;
        }
        extradata_copy = (uint8_t *)av_malloc(extradata_len);
        if (extradata_copy == NULL) {
            ocula_close_format(&fmt, &avio);
            ocula_set_err(err_buf, err_cap, "failed to copy demux extradata");
            return OCULA_FF_ERR_ALLOC_FAILED;
        }
        memcpy(extradata_copy, par->extradata, extradata_len);
    }

    OculaDemuxPacket *pkts = (OculaDemuxPacket *)calloc(max_packets, sizeof(OculaDemuxPacket));
    if (pkts == NULL) {
        av_free(extradata_copy);
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "failed to allocate demux packet array");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    AVPacket *pkt = av_packet_alloc();
    if (pkt == NULL) {
        ocula_ff_free_demux(extradata_copy, pkts, 0);
        ocula_close_format(&fmt, &avio);
        ocula_set_err(err_buf, err_cap, "failed to allocate AVPacket for demux");
        return OCULA_FF_ERR_ALLOC_FAILED;
    }

    size_t count = 0;
    uint64_t total_pkt_bytes = (uint64_t)extradata_len;
    while (count < max_packets) {
        int r = av_read_frame(fmt, pkt);
        if (r < 0) {
            break;
        }
        if (pkt->stream_index != stream_idx || pkt->size <= 0 || pkt->data == NULL) {
            av_packet_unref(pkt);
            continue;
        }
        size_t p_len = (size_t)pkt->size;
        if ((uint64_t)p_len > max_buf_bytes || total_pkt_bytes > max_buf_bytes - (uint64_t)p_len) {
            av_packet_unref(pkt);
            av_packet_free(&pkt);
            ocula_ff_free_demux(extradata_copy, pkts, count);
            ocula_close_format(&fmt, &avio);
            ocula_set_err(err_buf, err_cap, "cumulative demux packet payload exceeds memory limit");
            return OCULA_FF_ERR_MEMORY_LIMIT;
        }
        total_pkt_bytes += (uint64_t)p_len;
        uint8_t *p_buf = (uint8_t *)av_malloc(p_len);
        if (p_buf == NULL) {
            av_packet_unref(pkt);
            av_packet_free(&pkt);
            ocula_ff_free_demux(extradata_copy, pkts, count);
            ocula_close_format(&fmt, &avio);
            ocula_set_err(err_buf, err_cap, "failed to copy demux packet payload");
            return OCULA_FF_ERR_ALLOC_FAILED;
        }
        memcpy(p_buf, pkt->data, p_len);
        pkts[count].data = p_buf;
        pkts[count].data_len = p_len;
        int64_t raw_ts = pkt->pts != AV_NOPTS_VALUE ? pkt->pts : pkt->dts;
        pkts[count].pts_100ns = raw_ts != AV_NOPTS_VALUE ? ocula_rescale_to_100ns(raw_ts, stream->time_base) : 0;
        pkts[count].duration_100ns = pkt->duration > 0 ? ocula_rescale_to_100ns(pkt->duration, stream->time_base) : 333333;
        pkts[count].is_keyframe = (pkt->flags & AV_PKT_FLAG_KEY) != 0 ? 1u : 0u;
        count++;
        av_packet_unref(pkt);
    }

    av_packet_free(&pkt);
    ocula_close_format(&fmt, &avio);

    *out_extradata = extradata_copy;
    *out_extradata_len = extradata_len;
    *out_packets = pkts;
    *out_packet_count = count;
    return OCULA_FF_OK;
}
