/* Windows/Node 的 H1 宿主验证。目标 SDK 的模块注册和资源回收还需单独适配。 */
#define NAPI_VERSION 8
#include <node_api.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include "bridge.h"

typedef struct Work Work;
typedef struct {
    SlhHandle handle;
    uint32_t state;
    Work *pending;
} Session;

struct Work {
    /* 下列字段仅由 JS 线程读取和写入。root 保证宿主对象活到 complete。 */
    Session *owner;
    napi_ref root;
    napi_async_work task;
    napi_deferred result;
    /* execute 只访问以下独占字段和 Rust C ABI。 */
    SlhHandle handle;
    uint32_t query, status;
    SlhBatch header;
    SlhRow rows[SLH_MAX_ROWS];
    uint8_t text[SLH_MAX_ROWS * SLH_MAX_TEXT_BYTES];
};

static const napi_type_tag TAG = {UINT64_C(0xc281df6f80ed4ce0), UINT64_C(0xa56cde4479958fb1)};
static atomic_uint in_flight;

static napi_value number(napi_env env, uint32_t value) {
    napi_value out;
    return napi_create_uint32(env, value, &out) == napi_ok ? out : NULL;
}

static napi_value fail(napi_env env, uint32_t status) {
    napi_throw(env, number(env, status));
    return NULL;
}

static napi_value version(napi_env env, napi_callback_info info) {
    (void)info;
    return number(env, slh_abi_version());
}

static napi_value core_api_version(napi_env env, napi_callback_info info) {
    (void)info;
    return number(env, slh_core_api_version());
}

static void release(napi_env env, void *data, void *hint) {
    (void)env;
    (void)hint;
    Session *owner = data;
    slh_close(owner->handle);
    if (owner->pending) owner->pending->owner = NULL;
    free(owner);
}

static napi_value open_room(napi_env env, napi_callback_info info) {
    size_t argc = 1, len = 0, copied = 0;
    napi_value arg, out;
    char id[SLH_MAX_TEXT_BYTES + 1];
    if (napi_get_cb_info(env, info, &argc, &arg, NULL, NULL) != napi_ok || argc != 1 ||
        napi_get_value_string_utf8(env, arg, NULL, 0, &len) != napi_ok || !len)
        return fail(env, SLH_INVALID);
    if (len > SLH_MAX_TEXT_BYTES) return fail(env, SLH_TOO_LONG);
    if (napi_get_value_string_utf8(env, arg, id, sizeof(id), &copied) != napi_ok || copied != len)
        return fail(env, SLH_UTF8);
    Session *owner = calloc(1, sizeof(*owner));
    if (!owner) return fail(env, SLH_INTERNAL);
    uint32_t status = slh_open(SLH_ABI_V1, (const uint8_t *)id, (uint32_t)len, &owner->handle);
    if (status != SLH_OK) {
        free(owner);
        return fail(env, status);
    }
    if (napi_create_object(env, &out) != napi_ok || napi_type_tag_object(env, out, &TAG) != napi_ok ||
        napi_wrap(env, out, owner, release, NULL, NULL) != napi_ok) {
        release(env, owner, NULL);
        return fail(env, SLH_INTERNAL);
    }
    return out;
}

static Session *session(napi_env env, napi_value object) {
    bool tagged = false;
    void *data = NULL;
    if (napi_check_object_type_tag(env, object, &TAG, &tagged) != napi_ok || !tagged ||
        napi_unwrap(env, object, &data) != napi_ok) return NULL;
    return data;
}

static void execute(napi_env env, void *data) {
    (void)env;
    Work *job = data;
    job->header = (SlhBatch){SLH_ABI_V1, sizeof(SlhRow), 0, sizeof(job->rows), 0, sizeof(job->text)};
    job->status = slh_read(job->handle, job->query, sizeof(SlhBatch), &job->header, job->rows, job->text);
}

/* 一次返回一批，长度与偏移均为字节。调用方只读自己拥有的 ArrayBuffer。 */
static napi_value pack(napi_env env, Work *job) {
    SlhBatch h = job->header;
    if (h.abi_version != SLH_ABI_V1 || h.stride != sizeof(SlhRow) ||
        h.count > SLH_MAX_ROWS || h.text_bytes > sizeof(job->text)) return NULL;
    h.capacity_bytes = h.count * h.stride;
    h.text_capacity_bytes = h.text_bytes;
    size_t bytes = sizeof(h) + h.capacity_bytes + h.text_bytes;
    napi_value buffer;
    void *raw;
    if (napi_create_arraybuffer(env, bytes, &raw, &buffer) != napi_ok) return NULL;
    uint8_t *dst = raw;
    memcpy(dst, &h, sizeof(h));
    memcpy(dst + sizeof(h), job->rows, h.capacity_bytes);
    memcpy(dst + sizeof(h) + h.capacity_bytes, job->text, h.text_bytes);
    return buffer;
}

static void dispose(napi_env env, Work *job) {
    if (job->task) napi_delete_async_work(env, job->task);
    if (job->root) napi_delete_reference(env, job->root);
    free(job);
    atomic_fetch_sub(&in_flight, 1);
}

static void complete(napi_env env, napi_status status, void *data) {
    Work *job = data;
    if (job->owner) job->owner->pending = NULL;
    if (job->owner && job->result) {
        uint32_t code = status == napi_ok ? job->status : SLH_INTERNAL;
        napi_value batch = code == SLH_OK ? pack(env, job) : NULL;
        if (batch) napi_resolve_deferred(env, job->result, batch);
        else napi_reject_deferred(env, job->result, number(env, code == SLH_OK ? SLH_INTERNAL : code));
    }
    dispose(env, job);
}

static napi_value read_batch(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2], name, promise;
    double query;
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != 2 ||
        napi_get_value_double(env, args[1], &query) != napi_ok ||
        !(query == SLH_ROOM || query == SLH_MESSAGES || query == SLH_REPLAY))
        return fail(env, SLH_INVALID);
    Session *owner = session(env, args[0]);
    if (!owner) return fail(env, SLH_INVALID);
    if (owner->state) return fail(env, owner->state);
    if (owner->pending) return fail(env, SLH_BUSY);
    /* 即使反复创建后立即关闭，尚未收到 complete 的工作项也有总量限制。 */
    if (atomic_fetch_add(&in_flight, 1) >= 32) {
        atomic_fetch_sub(&in_flight, 1);
        return fail(env, SLH_BUSY);
    }
    Work *job = calloc(1, sizeof(*job));
    if (!job) {
        atomic_fetch_sub(&in_flight, 1);
        return fail(env, SLH_INTERNAL);
    }
    job->owner = owner;
    job->handle = owner->handle;
    job->query = (uint32_t)query;
    if (napi_create_reference(env, args[0], 1, &job->root) != napi_ok ||
        napi_create_string_utf8(env, "slh.read", NAPI_AUTO_LENGTH, &name) != napi_ok ||
        napi_create_async_work(env, NULL, name, execute, complete, job, &job->task) != napi_ok ||
        napi_create_promise(env, &job->result, &promise) != napi_ok) {
        dispose(env, job);
        return fail(env, SLH_INTERNAL);
    }
    if (napi_queue_async_work(env, job->task) != napi_ok) {
        napi_reject_deferred(env, job->result, number(env, SLH_INTERNAL));
        dispose(env, job);
        return promise;
    }
    owner->pending = job;
    return promise;
}

static napi_value stop(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value arg;
    void *closing;
    if (napi_get_cb_info(env, info, &argc, &arg, NULL, &closing) != napi_ok || argc != 1)
        return fail(env, SLH_INVALID);
    Session *owner = session(env, arg);
    if (!owner) return fail(env, SLH_INVALID);
    uint32_t status = closing ? slh_close(owner->handle) : slh_cancel(owner->handle);
    if (status != SLH_OK) return fail(env, status);
    owner->state = closing ? SLH_CLOSED : SLH_CANCELLED;
    Work *job = owner->pending;
    if (job && job->result) {
        /* 已开始的任务可能无法取消。此处结算一次，迟到的 complete 只回收资源。 */
        napi_cancel_async_work(env, job->task);
        napi_deferred result = job->result;
        job->result = NULL;
        napi_reject_deferred(env, result, number(env, owner->state));
    }
    return number(env, SLH_OK);
}

NAPI_MODULE_INIT() {
    static int closing;
    napi_property_descriptor methods[] = {
        {"version", NULL, version, NULL, NULL, NULL, napi_default, NULL},
        {"coreApiVersion", NULL, core_api_version, NULL, NULL, NULL, napi_default, NULL},
        {"open", NULL, open_room, NULL, NULL, NULL, napi_default, NULL},
        {"read", NULL, read_batch, NULL, NULL, NULL, napi_default, NULL},
        {"cancel", NULL, stop, NULL, NULL, NULL, napi_default, NULL},
        {"close", NULL, stop, NULL, NULL, NULL, napi_default, &closing},
    };
    if (napi_define_properties(env, exports, sizeof(methods) / sizeof(methods[0]), methods) != napi_ok)
        return fail(env, SLH_INTERNAL);
    return exports;
}
