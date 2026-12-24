#include "native_player.h"
#include "simple_live_ohos.h"
#include "vault.h"

#include <cstring>
#include <hilog/log.h>
#include <mutex>
#include <napi/native_api.h>
#include <string>
#include <vector>

#undef LOG_DOMAIN
#undef LOG_TAG
#define LOG_DOMAIN 0x3201
#define LOG_TAG "SimpleLiveNapi"

namespace {

std::mutex g_tsfn_mu;
napi_threadsafe_function g_player_tsfn = nullptr;
napi_threadsafe_function g_clip_tsfn = nullptr;

std::string get_string_arg(napi_env env, napi_value val) {
    size_t len = 0;
    if (napi_get_value_string_utf8(env, val, nullptr, 0, &len) != napi_ok) {
        return "";
    }
    std::string out(len, '\0');
    napi_get_value_string_utf8(env, val, out.data(), len + 1, &len);
    out.resize(len);
    return out;
}

uint64_t get_u64_arg(napi_env env, napi_value val) {
    napi_valuetype type = napi_undefined;
    napi_typeof(env, val, &type);
    if (type == napi_string) {
        std::string s = get_string_arg(env, val);
        return s.empty() ? 0 : std::strtoull(s.c_str(), nullptr, 10);
    }
    if (type == napi_bigint) {
        uint64_t out = 0;
        bool lossless = false;
        napi_get_value_bigint_uint64(env, val, &out, &lossless);
        return out;
    }
    double d = 0.0;
    napi_get_value_double(env, val, &d);
    return d > 0.0 ? static_cast<uint64_t>(d) : 0;
}

int32_t get_i32_arg(napi_env env, napi_value val) {
    int32_t out = 0;
    napi_get_value_int32(env, val, &out);
    return out;
}

int64_t get_i64_arg(napi_env env, napi_value val) {
    int64_t out = 0;
    napi_get_value_int64(env, val, &out);
    return out;
}

double get_double_arg(napi_env env, napi_value val) {
    double out = 0.0;
    napi_get_value_double(env, val, &out);
    return out;
}

bool get_bool_arg(napi_env env, napi_value val) {
    bool out = false;
    napi_get_value_bool(env, val, &out);
    return out;
}

napi_value make_string(napi_env env, const std::string& s) {
    napi_value out = nullptr;
    napi_create_string_utf8(env, s.c_str(), s.size(), &out);
    return out;
}

void call_js_string(napi_env env, napi_value js_cb, void*, void* data) {
    auto* msg = static_cast<std::string*>(data);
    if (env != nullptr && js_cb != nullptr && msg != nullptr) {
        napi_value arg = make_string(env, *msg);
        napi_value undefined = nullptr;
        napi_get_undefined(env, &undefined);
        napi_value result = nullptr;
        napi_call_function(env, undefined, js_cb, 1, &arg, &result);
    }
    delete msg;
}

// ---- 异步 JSON RPC ----
struct InvokeWork {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    std::string method;
    std::string params;
    std::string result;
};

void execute_invoke(napi_env, void* data) {
    auto* req = static_cast<InvokeWork*>(data);
    char* raw = sl_ohos_invoke_json(req->method.c_str(), req->params.c_str());
    if (raw != nullptr) {
        req->result = raw;
        sl_ohos_string_free(raw);
    } else {
        req->result = "{\"ok\":false,\"error\":\"Malformed\",\"message\":\"null_response\"}";
    }
    if (req->result.find("\"ok\":false") != std::string::npos) {
        // 仅记录方法名与错误类型，不记录任何参数或响应内容
        std::string err_code = "unknown";
        size_t pos = req->result.find("\"error\":\"");
        if (pos != std::string::npos) {
            size_t start = pos + 9;
            size_t end = req->result.find('"', start);
            if (end != std::string::npos) {
                err_code = req->result.substr(start, end - start);
            }
        }
        OH_LOG_WARN(LOG_APP, "rpc failed method=%{public}s error=%{public}s", req->method.c_str(), err_code.c_str());
    }
}

void complete_invoke(napi_env env, napi_status, void* data) {
    auto* req = static_cast<InvokeWork*>(data);
    napi_resolve_deferred(env, req->deferred, make_string(env, req->result));
    napi_delete_async_work(env, req->work);
    delete req;
}

napi_value napi_init_native(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc < 1) {
        napi_throw_error(env, nullptr, "filesDir required");
        return nullptr;
    }
    std::string files_dir = get_string_arg(env, args[0]);
    simple_live::vault_init(files_dir);
    sl_ohos_register_vault_callbacks(
        simple_live::vault_load_c,
        simple_live::vault_store_c,
        simple_live::vault_remove_c,
        simple_live::vault_free_c
    );
    OH_LOG_INFO(LOG_APP, "initNative completed");
    napi_value ok = nullptr;
    napi_get_boolean(env, true, &ok);
    return ok;
}

napi_value napi_invoke_async(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc < 2) {
        napi_throw_error(env, nullptr, "method and paramsJson required");
        return nullptr;
    }
    auto* req = new InvokeWork();
    req->method = get_string_arg(env, args[0]);
    req->params = get_string_arg(env, args[1]);
    napi_value promise = nullptr;
    napi_create_promise(env, &req->deferred, &promise);
    napi_value name = make_string(env, "sl_invoke");
    napi_create_async_work(env, nullptr, name, execute_invoke, complete_invoke, req, &req->work);
    napi_queue_async_work(env, req->work);
    return promise;
}

napi_value napi_invoke_sync(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc < 2) {
        return make_string(env, "{\"ok\":false,\"error\":\"InvalidInput\",\"message\":\"missing args\"}");
    }
    std::string method = get_string_arg(env, args[0]);
    std::string params = get_string_arg(env, args[1]);
    char* raw = sl_ohos_invoke_json(method.c_str(), params.c_str());
    std::string result = raw != nullptr ? raw : "{\"ok\":false,\"error\":\"Malformed\",\"message\":\"null\"}";
    if (raw != nullptr) {
        sl_ohos_string_free(raw);
    }
    return make_string(env, result);
}

napi_value napi_release_handle(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc >= 1) {
        sl_ohos_release_handle(get_u64_arg(env, args[0]));
    }
    return nullptr;
}

// ---- 读取抖音临时封面 ----
struct ReadCoverWork {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    uint64_t req = 0;
    uint64_t cover = 0;
    uint8_t* ptr = nullptr;
    size_t len = 0;
    std::string err;
    int32_t rc = -1;
};

void execute_read_cover(napi_env, void* data) {
    auto* w = static_cast<ReadCoverWork*>(data);
    char* err_ptr = nullptr;
    w->rc = sl_ohos_read_card_cover(w->req, w->cover, &w->ptr, &w->len, &err_ptr);
    if (err_ptr != nullptr) {
        w->err = err_ptr;
        sl_ohos_string_free(err_ptr);
    }
}

void complete_read_cover(napi_env env, napi_status, void* data) {
    auto* w = static_cast<ReadCoverWork*>(data);
    if (w->rc == 0) {
        void* js_data = nullptr;
        napi_value buf = nullptr;
        napi_create_arraybuffer(env, w->len, &js_data, &buf);
        if (w->len > 0 && w->ptr != nullptr && js_data != nullptr) {
            std::memcpy(js_data, w->ptr, w->len);
        }
        sl_ohos_bytes_free(w->ptr, w->len);
        napi_resolve_deferred(env, w->deferred, buf);
    } else {
        napi_reject_deferred(env, w->deferred, make_string(env, w->err));
    }
    napi_delete_async_work(env, w->work);
    delete w;
}

napi_value napi_read_card_cover(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    auto* w = new ReadCoverWork();
    if (argc >= 2) {
        w->req = get_u64_arg(env, args[0]);
        w->cover = get_u64_arg(env, args[1]);
    }
    napi_value promise = nullptr;
    napi_create_promise(env, &w->deferred, &promise);
    napi_create_async_work(env, nullptr, make_string(env, "sl_cover"), execute_read_cover, complete_read_cover, w, &w->work);
    napi_queue_async_work(env, w->work);
    return promise;
}

// ---- ZIP 分块追加 ----
struct ZipAppendWork {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    uint64_t zip = 0;
    std::vector<uint8_t> bytes;
    std::string err;
    int32_t rc = -1;
};

void execute_zip_append(napi_env, void* data) {
    auto* w = static_cast<ZipAppendWork*>(data);
    char* err_ptr = nullptr;
    w->rc = sl_ohos_zip_append(w->zip, w->bytes.data(), w->bytes.size(), &err_ptr);
    if (err_ptr != nullptr) {
        w->err = err_ptr;
        sl_ohos_string_free(err_ptr);
    }
}

void complete_zip_append(napi_env env, napi_status, void* data) {
    auto* w = static_cast<ZipAppendWork*>(data);
    if (w->rc == 0) {
        napi_value undefined = nullptr;
        napi_get_undefined(env, &undefined);
        napi_resolve_deferred(env, w->deferred, undefined);
    } else {
        napi_reject_deferred(env, w->deferred, make_string(env, w->err));
    }
    napi_delete_async_work(env, w->work);
    delete w;
}

napi_value napi_zip_append(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    auto* w = new ZipAppendWork();
    if (argc >= 2) {
        w->zip = get_u64_arg(env, args[0]);
        void* raw = nullptr;
        size_t len = 0;
        if (napi_get_arraybuffer_info(env, args[1], &raw, &len) == napi_ok && raw != nullptr && len > 0) {
            auto* p = static_cast<uint8_t*>(raw);
            w->bytes.assign(p, p + len);
        }
    }
    napi_value promise = nullptr;
    napi_create_promise(env, &w->deferred, &promise);
    napi_create_async_work(env, nullptr, make_string(env, "sl_zip"), execute_zip_append, complete_zip_append, w, &w->work);
    napi_queue_async_work(env, w->work);
    return promise;
}

// ---- 备份分块读取 ----
struct BackupChunkWork {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    uint64_t backup = 0;
    uint8_t* ptr = nullptr;
    size_t len = 0;
    std::string err;
    int32_t rc = -1;
};

void execute_backup_chunk(napi_env, void* data) {
    auto* w = static_cast<BackupChunkWork*>(data);
    char* err_ptr = nullptr;
    w->rc = sl_ohos_backup_read_chunk(w->backup, &w->ptr, &w->len, &err_ptr);
    if (err_ptr != nullptr) {
        w->err = err_ptr;
        sl_ohos_string_free(err_ptr);
    }
}

void complete_backup_chunk(napi_env env, napi_status, void* data) {
    auto* w = static_cast<BackupChunkWork*>(data);
    if (w->rc == 0) {
        void* js_data = nullptr;
        napi_value buf = nullptr;
        napi_create_arraybuffer(env, w->len, &js_data, &buf);
        if (w->len > 0 && w->ptr != nullptr && js_data != nullptr) {
            std::memcpy(js_data, w->ptr, w->len);
        }
        sl_ohos_bytes_free(w->ptr, w->len);
        napi_resolve_deferred(env, w->deferred, buf);
    } else {
        napi_reject_deferred(env, w->deferred, make_string(env, w->err));
    }
    napi_delete_async_work(env, w->work);
    delete w;
}

napi_value napi_backup_read_chunk(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    auto* w = new BackupChunkWork();
    if (argc >= 1) {
        w->backup = get_u64_arg(env, args[0]);
    }
    napi_value promise = nullptr;
    napi_create_promise(env, &w->deferred, &promise);
    napi_create_async_work(env, nullptr, make_string(env, "sl_backup"), execute_backup_chunk, complete_backup_chunk, w, &w->work);
    napi_queue_async_work(env, w->work);
    return promise;
}

// ---- 斗鱼二进制收包 ----
napi_value napi_douyu_send_binary(napi_env env, napi_callback_info info) {
    size_t argc = 3;
    napi_value args[3] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc >= 3) {
        uint64_t handle = get_u64_arg(env, args[0]);
        int64_t conn_id = get_i64_arg(env, args[1]);
        void* raw = nullptr;
        size_t len = 0;
        if (napi_get_arraybuffer_info(env, args[2], &raw, &len) == napi_ok && raw != nullptr && len > 0) {
            sl_ohos_douyu_binary(handle, conn_id, static_cast<uint8_t*>(raw), len);
        }
    }
    return nullptr;
}

// ---- 临时直链剪贴板桥接 ----
napi_value napi_set_clipboard_callback(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    std::lock_guard<std::mutex> lock(g_tsfn_mu);
    if (g_clip_tsfn != nullptr) {
        napi_release_threadsafe_function(g_clip_tsfn, napi_tsfn_release);
        g_clip_tsfn = nullptr;
    }
    if (argc >= 1) {
        napi_create_threadsafe_function(
            env, args[0], nullptr, make_string(env, "sl_clip"), 0, 1,
            nullptr, nullptr, nullptr, call_js_string, &g_clip_tsfn);
    }
    return nullptr;
}

int32_t clipboard_trampoline(const char* url_utf8, void*) {
    if (url_utf8 == nullptr) {
        return 0;
    }
    std::lock_guard<std::mutex> lock(g_tsfn_mu);
    if (g_clip_tsfn == nullptr) {
        return 0;
    }
    auto* payload = new std::string(url_utf8);
    napi_status st = napi_call_threadsafe_function(g_clip_tsfn, payload, napi_tsfn_nonblocking);
    if (st != napi_ok) {
        delete payload;
        return 0;
    }
    return 1;
}

napi_value napi_ticket_copy_link(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    int32_t rc = -1;
    if (argc >= 2) {
        rc = sl_ohos_ticket_copy_link(get_u64_arg(env, args[0]), get_i32_arg(env, args[1]), clipboard_trampoline, nullptr);
    }
    napi_value ok = nullptr;
    napi_get_boolean(env, rc > 0, &ok);
    return ok;
}

// ---- 原生播放器 N-API ----
struct PlayerMessage {
    uint64_t generation;
    std::string json;
};

void call_js_player(napi_env env, napi_value js_cb, void*, void* data) {
    auto* msg = static_cast<PlayerMessage*>(data);
    if (env != nullptr && js_cb != nullptr && msg != nullptr && simple_live::player_is_current(msg->generation)) {
        napi_value arg = make_string(env, msg->json);
        napi_value undefined = nullptr;
        napi_get_undefined(env, &undefined);
        napi_call_function(env, undefined, js_cb, 1, &arg, nullptr);
    }
    delete msg;
}

napi_value napi_player_set_callback(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    std::lock_guard<std::mutex> lock(g_tsfn_mu);
    if (g_player_tsfn != nullptr) {
        napi_release_threadsafe_function(g_player_tsfn, napi_tsfn_release);
        g_player_tsfn = nullptr;
    }
    if (argc >= 1) {
        napi_create_threadsafe_function(
            env, args[0], nullptr, make_string(env, "sl_player"), 0, 1,
            nullptr, nullptr, nullptr, call_js_player, &g_player_tsfn);
        simple_live::player_set_event_callback([](uint64_t generation, const std::string& json) {
            std::lock_guard<std::mutex> lk(g_tsfn_mu);
            if (g_player_tsfn == nullptr) {
                return;
            }
            auto* copy = new PlayerMessage{generation, json};
            if (napi_call_threadsafe_function(g_player_tsfn, copy, napi_tsfn_nonblocking) != napi_ok) {
                delete copy;
            }
        });
    } else {
        simple_live::player_set_event_callback(nullptr);
    }
    return nullptr;
}

napi_value napi_player_set_surface(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc >= 1) {
        simple_live::player_set_surface(get_u64_arg(env, args[0]));
    }
    return nullptr;
}

napi_value napi_player_detach_surface(napi_env, napi_callback_info) {
    simple_live::player_detach_surface();
    return nullptr;
}

napi_value napi_player_set_buffer(napi_env env, napi_callback_info info) {
    size_t argc = 5;
    napi_value args[5] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc >= 5) {
        simple_live::PlayerBufferConfig cfg;
        cfg.target_buffer_ms = get_i64_arg(env, args[0]);
        cfg.resume_buffer_ms = get_i64_arg(env, args[1]);
        cfg.catch_up_start_ms = get_i64_arg(env, args[2]);
        cfg.catch_up_stop_ms = get_i64_arg(env, args[3]);
        cfg.max_drop_ahead_ms = get_i64_arg(env, args[4]);
        simple_live::player_set_buffer_profile(cfg);
    }
    return nullptr;
}

napi_value napi_player_set_volume(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc >= 1) {
        simple_live::player_set_volume(static_cast<float>(get_double_arg(env, args[0])));
    }
    return nullptr;
}

napi_value napi_player_set_muted(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc >= 1) {
        simple_live::player_set_muted(get_bool_arg(env, args[0]));
    }
    return nullptr;
}

napi_value napi_player_set_paused(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc >= 1) {
        simple_live::player_set_paused(get_bool_arg(env, args[0]));
    }
    return nullptr;
}

napi_value napi_player_set_prefer_software(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc >= 1) {
        simple_live::player_set_prefer_software(get_bool_arg(env, args[0]));
    }
    return nullptr;
}

struct OpenPlayerWork {
    uint64_t generation = simple_live::player_begin_request();
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    uint64_t ticket = 0;
    int32_t index = 0;
    bool ok = false;
    std::string err;
};

void execute_open_player(napi_env, void* data) {
    auto* w = static_cast<OpenPlayerWork*>(data);
    if (w->deferred == nullptr) {
        simple_live::player_stop(w->generation);
    } else {
        w->ok = simple_live::player_open_ticket(w->generation, w->ticket, w->index, w->err);
    }
}

void complete_open_player(napi_env env, napi_status, void* data) {
    auto* w = static_cast<OpenPlayerWork*>(data);
    if (w->deferred != nullptr) {
        std::string resp = w->ok ? "{\"ok\":true}" : (w->err.empty() ? "{\"ok\":false,\"error\":\"network\"}" : w->err);
        if (!simple_live::player_is_current(w->generation)) {
            resp = "{\"ok\":false,\"error\":\"cancelled\"}";
        }
        napi_resolve_deferred(env, w->deferred, make_string(env, resp));
    }
    napi_delete_async_work(env, w->work);
    delete w;
}

napi_value napi_player_open(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2] = {};
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    auto* w = new OpenPlayerWork();
    if (argc >= 2) {
        w->ticket = get_u64_arg(env, args[0]);
        w->index = get_i32_arg(env, args[1]);
    }
    napi_value promise = nullptr;
    napi_create_promise(env, &w->deferred, &promise);
    napi_create_async_work(env, nullptr, make_string(env, "sl_popen"), execute_open_player, complete_open_player, w, &w->work);
    napi_queue_async_work(env, w->work);
    return promise;
}

napi_value napi_player_stop(napi_env env, napi_callback_info) {
    auto* w = new OpenPlayerWork();
    if (napi_create_async_work(env, nullptr, make_string(env, "sl_pstop"), execute_open_player,
                               complete_open_player, w, &w->work) != napi_ok ||
        napi_queue_async_work(env, w->work) != napi_ok) {
        if (w->work != nullptr) {
            napi_delete_async_work(env, w->work);
        }
        simple_live::player_stop(w->generation);
        delete w;
    }
    return nullptr;
}

napi_value napi_player_get_stats(napi_env env, napi_callback_info) {
    return make_string(env, simple_live::player_get_stats_json());
}

EXTERN_C_START
static napi_value Init(napi_env env, napi_value exports) {
    napi_property_descriptor desc[] = {
        { "initNative", nullptr, napi_init_native, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "invokeAsync", nullptr, napi_invoke_async, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "invokeSync", nullptr, napi_invoke_sync, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "releaseHandle", nullptr, napi_release_handle, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "readCardCoverAsync", nullptr, napi_read_card_cover, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "zipAppendAsync", nullptr, napi_zip_append, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "backupReadChunkAsync", nullptr, napi_backup_read_chunk, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "douyuSendBinary", nullptr, napi_douyu_send_binary, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "setClipboardCallback", nullptr, napi_set_clipboard_callback, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "ticketCopyLink", nullptr, napi_ticket_copy_link, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerSetEventCallback", nullptr, napi_player_set_callback, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerSetSurface", nullptr, napi_player_set_surface, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerDetachSurface", nullptr, napi_player_detach_surface, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerSetBufferProfile", nullptr, napi_player_set_buffer, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerSetVolume", nullptr, napi_player_set_volume, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerSetMuted", nullptr, napi_player_set_muted, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerSetPaused", nullptr, napi_player_set_paused, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerSetPreferSoftware", nullptr, napi_player_set_prefer_software, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerOpenAsync", nullptr, napi_player_open, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerStop", nullptr, napi_player_stop, nullptr, nullptr, nullptr, napi_default, nullptr },
        { "playerGetStats", nullptr, napi_player_get_stats, nullptr, nullptr, nullptr, napi_default, nullptr },
    };
    napi_define_properties(env, exports, sizeof(desc) / sizeof(desc[0]), desc);
    return exports;
}
EXTERN_C_END

static napi_module entryModule = {
    .nm_version = 1,
    .nm_flags = 0,
    .nm_filename = nullptr,
    .nm_register_func = Init,
    .nm_modname = "entry",
    .nm_priv = nullptr,
    .reserved = { 0 },
};

extern "C" __attribute__((constructor)) void RegisterEntryModule(void) {
    napi_module_register(&entryModule);
}

}  // namespace
