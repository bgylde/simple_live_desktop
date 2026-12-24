#ifndef SIMPLE_LIVE_OHOS_H
#define SIMPLE_LIVE_OHOS_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 宿主 HUKS 加密存储回调。所有返回的字节缓冲由宿主分配，并由 free_fn 释放。
 * load_fn 返回值：
 *   1 = 找到且写入 *out_ptr / *out_len
 *   0 = 不存在（未保存）
 *  <0 = 存储不可用或解密失败
 */
typedef int32_t (*SlVaultLoadFn)(const char *key, uint8_t **out_ptr, size_t *out_len);
typedef int32_t (*SlVaultStoreFn)(const char *key, const uint8_t *data, size_t len);
typedef int32_t (*SlVaultRemoveFn)(const char *key);
typedef void (*SlVaultFreeFn)(uint8_t *ptr, size_t len);

/* 注册 HUKS 凭据回调（须在应用初始化时调用一次）。 */
void sl_ohos_register_vault_callbacks(
    SlVaultLoadFn load_fn,
    SlVaultStoreFn store_fn,
    SlVaultRemoveFn remove_fn,
    SlVaultFreeFn free_fn
);

/* 通用 JSON RPC 调用。返回堆分配的 UTF-8 JSON 字符串，需用 sl_ohos_string_free 释放。
 * 响应格式：{"ok":true,"data":...} 或 {"ok":false,"error":"...","message":"..."}
 */
char *sl_ohos_invoke_json(const char *method, const char *params_json);
void sl_ohos_string_free(char *ptr);
void sl_ohos_bytes_free(uint8_t *ptr, size_t len);

/* 释放句柄表中的任意 Rust 句柄（幂等）。 */
void sl_ohos_release_handle(uint64_t handle);

/* 零拷贝 / 二进制专用入口。 */
int32_t sl_ohos_read_card_cover(
    uint64_t req_handle,
    uint64_t cover_handle,
    uint8_t **out_ptr,
    size_t *out_len,
    char **out_err
);
int32_t sl_ohos_zip_append(uint64_t zip_handle, const uint8_t *data, size_t len, char **out_err);
int32_t sl_ohos_backup_read_chunk(
    uint64_t backup_handle,
    uint8_t **out_ptr,
    size_t *out_len,
    char **out_err
);
void sl_ohos_douyu_binary(uint64_t douyu_handle, int64_t conn_id, const uint8_t *data, size_t len);

/* 复制临时播放直链：仅通过回调写入系统剪贴板，不返回给 ArkTS 状态或日志。
 * 返回：1 = 已写入，0 = 未写入，-1 = 参数或票据错误。
 */
typedef int32_t (*SlClipboardWriteFn)(const char *url_utf8, void *ctx);
int32_t sl_ohos_ticket_copy_link(
    uint64_t ticket_handle,
    int32_t index,
    SlClipboardWriteFn write_fn,
    void *ctx
);

/* 统一媒体解封装会话（FLV / MPEG-TS / fMP4）。 */
enum SlMediaEventKind {
    SL_MEDIA_NONE = 0,
    SL_MEDIA_HEADER = 1,
    SL_MEDIA_VIDEO_CONFIG = 2,
    SL_MEDIA_AUDIO_CONFIG = 3,
    SL_MEDIA_VIDEO_SAMPLE = 4,
    SL_MEDIA_AUDIO_SAMPLE = 5,
    SL_MEDIA_VIDEO_END = 6,
    SL_MEDIA_EOF = 7,
    SL_MEDIA_ERROR = 8,
};

enum SlVideoCodec {
    SL_VIDEO_UNKNOWN = 0,
    SL_VIDEO_AVC = 1,
    SL_VIDEO_HEVC = 2,
};

typedef struct SlMediaEvent {
    int32_t kind;
    int32_t video_codec;   /* SlVideoCodec */
    int32_t has_audio;
    int32_t has_video;
    int32_t width;
    int32_t height;
    int32_t bit_depth;
    int32_t sample_rate;
    int32_t channels;
    int32_t keyframe;
    int64_t config_id;
    int64_t timeline;
    int64_t dts_us;
    int64_t pts_us;
    uint8_t *data;
    size_t data_len;
    char *detail;          /* 错误/容器名 UTF-8 */
} SlMediaEvent;

typedef struct SlMediaStats {
    uint64_t received_bytes;
    int32_t container_kind; /* 0=unknown, 1=flv, 2=mpegts, 3=fmp4 */
    int32_t cancelled;
} SlMediaStats;

/* 从 PlaybackTicket 的指定线路创建并打开流解封装会话。
 * 成功时写入 *out_media_handle 并返回 0；失败返回 -1 并在 *out_err_json 填入错误 JSON。
 */
int32_t sl_ohos_media_open(
    uint64_t ticket_handle,
    int32_t source_index,
    uint64_t *out_media_handle,
    char **out_err_json
);

/* 可取消的打开方式。prepare 不联网，返回 0 表示票据或线路无效。
 * connect 在工作线程执行。调用方持有 reader 直至停止或切线，释放它会取消连接和后续读取。
 * 成功创建的 media 句柄仍由调用方单独释放。
 */
uint64_t sl_ohos_media_prepare(uint64_t ticket_handle, int32_t source_index);
int32_t sl_ohos_media_connect(uint64_t reader_handle, uint64_t *out_media_handle, char **out_err_json);

/* 阻塞读取并解封装下一个事件，供原生播放线程循环调用。 */
int32_t sl_ohos_media_poll(uint64_t media_handle, SlMediaEvent *out_event);
void sl_ohos_media_event_free(SlMediaEvent *event);
void sl_ohos_media_cancel(uint64_t media_handle);
int32_t sl_ohos_media_stats(uint64_t media_handle, SlMediaStats *out_stats);

#ifdef __cplusplus
}
#endif

#endif /* SIMPLE_LIVE_OHOS_H */
