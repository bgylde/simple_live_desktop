#ifndef SIMPLE_LIVE_HARMONY_BRIDGE_H
#define SIMPLE_LIVE_HARMONY_BRIDGE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 试验接口，仅用于 H1 离线对照。句柄在原生侧保管，不转成 JS Number。 */
#define SLH_ABI_V1 1u
#define SLH_MAX_ROWS 64u
#define SLH_MAX_TEXT_BYTES 384u
typedef uint64_t SlhHandle;
enum SlhStatus {
    SLH_OK = 0, SLH_VERSION = 1, SLH_INVALID = 2, SLH_CAPACITY = 3,
    SLH_UTF8 = 4, SLH_TOO_LONG = 5, SLH_NOT_FOUND = 6, SLH_CANCELLED = 7,
    SLH_CLOSED = 8, SLH_BUSY = 9, SLH_INTERNAL = 10
};
enum SlhQuery { SLH_ROOM = 1, SLH_MESSAGES = 2, SLH_REPLAY = 3 };
enum SlhRole {
    SLH_SITE = 1, SLH_ID = 2, SLH_TITLE = 3, SLH_QUALITY = 4,
    SLH_SCROLL = 5, SLH_TOP = 6, SLH_BOTTOM = 7
};
typedef struct {
    uint32_t abi_version, stride, count, capacity_bytes;
    uint32_t text_bytes, text_capacity_bytes;
} SlhBatch;
typedef struct {
    uint32_t offset, length, role, value;
} SlhRow;

/* 仅 slh_abi_version() 对应 slh_open 的 version 和 SlhBatch.abi_version。
 * 共享核心 API 版本独立演进。两个查询都不需要会话。 */
uint32_t slh_abi_version(void);
uint32_t slh_core_api_version(void);
/* room_id 是非空 UTF-8 字节串，长度不含 NUL。句柄仅在成功时写入。 */
uint32_t slh_open(uint32_t version, const uint8_t *room_id, uint32_t len, SlhHandle *out);
/* 所有输出区由调用者分配，必须对齐、可写、互不重叠，且在返回前保持有效。
 * 容量为零时 rows 和 text 可为空。SLH_CAPACITY 仅回填 count 和 text_bytes。
 * 成功时按 offset/length 读取 UTF-8。value 为开播标志、样例画质编号或 ARGB。 */
uint32_t slh_read(SlhHandle handle, uint32_t query, uint32_t header_bytes,
                  SlhBatch *header, SlhRow *rows, uint8_t *text);
uint32_t slh_cancel(SlhHandle handle);
uint32_t slh_close(SlhHandle handle);

#ifdef __cplusplus
}
#endif
#endif
