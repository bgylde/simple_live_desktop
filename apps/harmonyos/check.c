#include "bridge.h"
#include <assert.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>

_Static_assert(sizeof(SlhBatch) == 24 && _Alignof(SlhBatch) == 4, "SlhBatch");
_Static_assert(offsetof(SlhBatch, capacity_bytes) == 12 && offsetof(SlhBatch, text_bytes) == 16, "batch layout");
_Static_assert(sizeof(SlhRow) == 16 && _Alignof(SlhRow) == 4, "SlhRow");
_Static_assert(offsetof(SlhRow, role) == 8 && offsetof(SlhRow, value) == 12, "row layout");

static void expect(SlhRow row, const uint8_t *data, uint32_t role, const char *text) {
    assert(row.role == role && row.length == strlen(text));
    assert(memcmp(data + row.offset, text, row.length) == 0);
}

int main(void) {
    const uint8_t id[] = "123";
    SlhHandle handle = 0;
    assert(slh_abi_version() == SLH_ABI_V1);
    assert(slh_core_api_version() == 2u);
    assert(slh_open(99, id, 3, &handle) == SLH_VERSION);
    assert(slh_open(1, id, 0, &handle) == SLH_INVALID);
    assert(slh_open(1, id, UINT32_MAX, &handle) == SLH_TOO_LONG);
    assert(slh_open(1, NULL, 3, &handle) == SLH_INVALID);
    assert(slh_open(1, (const uint8_t *)"\xf0\x9f", 2, &handle) == SLH_UTF8);
    assert(slh_open(1, (const uint8_t *)"未知", 6, &handle) == SLH_NOT_FOUND);
    assert(handle == 0);

    for (unsigned n = 0; n < 100; n++) {
        SlhHandle previous = handle;
        assert(slh_open(1, id, 3, &handle) == SLH_OK && handle > previous);
        SlhRow rows[SLH_MAX_ROWS] = {0};
        uint8_t text[SLH_MAX_ROWS * SLH_MAX_TEXT_BYTES] = {0};
        SlhBatch batch = {1, sizeof(SlhRow), 0, 0, 0, 0};
        assert(slh_read(handle, SLH_ROOM, 23, &batch, NULL, NULL) == SLH_INVALID);
        assert(slh_read(handle, 99, sizeof(batch), &batch, NULL, NULL) == SLH_INVALID);
        batch.abi_version++;
        assert(slh_read(handle, SLH_ROOM, sizeof(batch), &batch, NULL, NULL) == SLH_VERSION);
        batch.abi_version--;
        batch.stride = UINT32_MAX;
        assert(slh_read(handle, SLH_ROOM, sizeof(batch), &batch, NULL, NULL) == SLH_INVALID);
        batch.stride = sizeof(SlhRow);
        for (uint32_t kind = SLH_ROOM; kind <= SLH_REPLAY; kind++) {
            batch.capacity_bytes = batch.text_capacity_bytes = 0;
            assert(slh_read(handle, kind, sizeof(batch), &batch, NULL, NULL) == SLH_CAPACITY);
            assert(batch.count > 0 && batch.count <= 64 && batch.text_bytes <= sizeof(text));
            batch.capacity_bytes = batch.count * batch.stride;
            batch.text_capacity_bytes = batch.text_bytes - 1;
            rows[0].offset = UINT32_MAX;
            text[0] = 0xff;
            assert(slh_read(handle, kind, sizeof(batch), &batch, rows, text) == SLH_CAPACITY);
            batch.text_capacity_bytes++;
            batch.capacity_bytes--;
            assert(slh_read(handle, kind, sizeof(batch), &batch, rows, text) == SLH_CAPACITY);
            assert(rows[0].offset == UINT32_MAX && text[0] == 0xff);
            batch.capacity_bytes++;
            assert(slh_read(handle, kind, sizeof(batch), &batch, NULL, NULL) == SLH_INVALID);
            assert(slh_read(handle, kind, sizeof(batch), &batch, rows, text) == SLH_OK);
            uint32_t end = 0;
            for (uint32_t i = 0; i < batch.count; i++) {
                assert(rows[i].offset == end && rows[i].length <= batch.text_bytes - end);
                end += rows[i].length;
            }
            assert(end == batch.text_bytes);
            if (kind == SLH_ROOM) {
                assert(batch.count == 5 && rows[2].value == 1);
                expect(rows[0], text, SLH_SITE, "huya");
                expect(rows[1], text, SLH_ID, "123");
                expect(rows[2], text, SLH_TITLE, "测试 🌅");
                expect(rows[3], text, SLH_QUALITY, "原画");
                expect(rows[4], text, SLH_QUALITY, "高清");
            } else if (kind == SLH_MESSAGES) {
                assert(batch.count == 2 && rows[1].value == 0xffaabbccu);
                expect(rows[0], text, SLH_SCROLL, "Cafe\xcc\x81");
                expect(rows[1], text, SLH_TOP, "你好 👋");
            } else {
                assert(batch.count == 64 && rows[8].role == SLH_BOTTOM);
            }
        }
        assert(slh_cancel(handle) == SLH_OK && slh_cancel(handle) == SLH_OK);
        assert(slh_read(handle, SLH_ROOM, sizeof(batch), &batch, rows, text) == SLH_CANCELLED);
        assert(slh_close(handle) == SLH_OK && slh_close(handle) == SLH_OK);
        assert(slh_read(handle, SLH_ROOM, sizeof(batch), &batch, rows, text) == SLH_CLOSED);
        assert(slh_cancel(handle) == SLH_CLOSED);
    }
    puts("H1 host bridge: 100 cycles passed");
}
