#include "vault.h"

#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <hilog/log.h>
#include <huks/native_huks_api.h>
#include <huks/native_huks_param.h>
#include <mutex>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

#undef LOG_DOMAIN
#undef LOG_TAG
#define LOG_DOMAIN 0x3201
#define LOG_TAG "SimpleLiveVault"

namespace simple_live {
namespace {

constexpr const char* kKeyAlias = "simple_live_ohos_vault_v1";
constexpr uint8_t kEnvelopeVersion = 1;
constexpr size_t kNonceLen = 12;
constexpr size_t kTagLen = 16;
constexpr size_t kMaxSecretBytes = 64 * 1024;

std::mutex g_vault_mutex;
std::string g_vault_dir;

void secure_zero(void* ptr, size_t len) {
    if (ptr == nullptr || len == 0) {
        return;
    }
    volatile uint8_t* p = static_cast<volatile uint8_t*>(ptr);
    while (len-- > 0) {
        *p++ = 0;
    }
}

bool valid_key_name(const char* key) {
    if (key == nullptr || key[0] == '\0') {
        return false;
    }
    size_t n = std::strlen(key);
    if (n > 64) {
        return false;
    }
    for (size_t i = 0; i < n; ++i) {
        char c = key[i];
        bool ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                  (c >= '0' && c <= '9') || c == '_' || c == '-';
        if (!ok) {
            return false;
        }
    }
    return true;
}

std::string file_path_for(const char* key) {
    return g_vault_dir + "/" + key + ".enc";
}

OH_Huks_Blob make_blob(const void* data, size_t len) {
    OH_Huks_Blob blob;
    blob.size = static_cast<uint32_t>(len);
    blob.data = const_cast<uint8_t*>(static_cast<const uint8_t*>(data));
    return blob;
}

bool fill_random_bytes(uint8_t* buf, size_t len) {
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return false;
    }
    size_t got = 0;
    while (got < len) {
        ssize_t n = read(fd, buf + got, len - got);
        if (n <= 0) {
            if (n < 0 && errno == EINTR) {
                continue;
            }
            close(fd);
            return false;
        }
        got += static_cast<size_t>(n);
    }
    close(fd);
    return true;
}

bool ensure_master_key() {
    OH_Huks_Blob alias = make_blob(kKeyAlias, std::strlen(kKeyAlias));
    OH_Huks_ParamSet* check_set = nullptr;
    OH_Huks_Result check_res = OH_Huks_InitParamSet(&check_set);
    if (check_res.errorCode != OH_HUKS_SUCCESS) {
        return false;
    }
    OH_Huks_Param storage_param = {};
    storage_param.tag = OH_HUKS_TAG_AUTH_STORAGE_LEVEL;
    storage_param.uint32Param = OH_HUKS_AUTH_STORAGE_LEVEL_DE;
    OH_Huks_AddParams(check_set, &storage_param, 1);
    OH_Huks_BuildParamSet(&check_set);

    OH_Huks_Result exists = OH_Huks_IsKeyItemExist(&alias, check_set);
    OH_Huks_FreeParamSet(&check_set);
    if (exists.errorCode == OH_HUKS_SUCCESS) {
        return true;
    }
    OH_LOG_INFO(LOG_APP, "HUKS key not found or check rc=%{public}d; generating master key", exists.errorCode);

    OH_Huks_Param gen_params[] = {
        { .tag = OH_HUKS_TAG_ALGORITHM, .uint32Param = OH_HUKS_ALG_AES },
        { .tag = OH_HUKS_TAG_KEY_SIZE, .uint32Param = OH_HUKS_AES_KEY_SIZE_256 },
        { .tag = OH_HUKS_TAG_PURPOSE, .uint32Param = OH_HUKS_KEY_PURPOSE_ENCRYPT | OH_HUKS_KEY_PURPOSE_DECRYPT },
        { .tag = OH_HUKS_TAG_BLOCK_MODE, .uint32Param = OH_HUKS_MODE_GCM },
        { .tag = OH_HUKS_TAG_PADDING, .uint32Param = OH_HUKS_PADDING_NONE },
        { .tag = OH_HUKS_TAG_DIGEST, .uint32Param = OH_HUKS_DIGEST_NONE },
        { .tag = OH_HUKS_TAG_AUTH_STORAGE_LEVEL, .uint32Param = OH_HUKS_AUTH_STORAGE_LEVEL_DE },
    };

    OH_Huks_ParamSet* gen_set = nullptr;
    if (OH_Huks_InitParamSet(&gen_set).errorCode != OH_HUKS_SUCCESS) {
        return false;
    }
    if (OH_Huks_AddParams(gen_set, gen_params, sizeof(gen_params) / sizeof(gen_params[0])).errorCode != OH_HUKS_SUCCESS ||
        OH_Huks_BuildParamSet(&gen_set).errorCode != OH_HUKS_SUCCESS) {
        OH_Huks_FreeParamSet(&gen_set);
        return false;
    }
    OH_Huks_Result gen_res = OH_Huks_GenerateKeyItem(&alias, gen_set, nullptr);
    OH_Huks_FreeParamSet(&gen_set);
    if (gen_res.errorCode != OH_HUKS_SUCCESS) {
        OH_LOG_ERROR(LOG_APP, "HUKS generate key failed: %{public}d", gen_res.errorCode);
        return false;
    }
    return true;
}

bool huks_encrypt(const char* key, const uint8_t* plain, size_t plain_len, std::vector<uint8_t>& out_envelope) {
    if (!ensure_master_key()) {
        return false;
    }
    uint8_t nonce[kNonceLen] = {};
    if (!fill_random_bytes(nonce, sizeof(nonce))) {
        return false;
    }
    OH_Huks_Blob alias = make_blob(kKeyAlias, std::strlen(kKeyAlias));
    OH_Huks_Param params[] = {
        { .tag = OH_HUKS_TAG_ALGORITHM, .uint32Param = OH_HUKS_ALG_AES },
        { .tag = OH_HUKS_TAG_PURPOSE, .uint32Param = OH_HUKS_KEY_PURPOSE_ENCRYPT },
        { .tag = OH_HUKS_TAG_KEY_SIZE, .uint32Param = OH_HUKS_AES_KEY_SIZE_256 },
        { .tag = OH_HUKS_TAG_BLOCK_MODE, .uint32Param = OH_HUKS_MODE_GCM },
        { .tag = OH_HUKS_TAG_PADDING, .uint32Param = OH_HUKS_PADDING_NONE },
        { .tag = OH_HUKS_TAG_DIGEST, .uint32Param = OH_HUKS_DIGEST_NONE },
        { .tag = OH_HUKS_TAG_NONCE, .blob = make_blob(nonce, sizeof(nonce)) },
        { .tag = OH_HUKS_TAG_ASSOCIATED_DATA, .blob = make_blob(key, std::strlen(key)) },
        { .tag = OH_HUKS_TAG_AUTH_STORAGE_LEVEL, .uint32Param = OH_HUKS_AUTH_STORAGE_LEVEL_DE },
    };

    OH_Huks_ParamSet* param_set = nullptr;
    if (OH_Huks_InitParamSet(&param_set).errorCode != OH_HUKS_SUCCESS) {
        return false;
    }
    if (OH_Huks_AddParams(param_set, params, sizeof(params) / sizeof(params[0])).errorCode != OH_HUKS_SUCCESS ||
        OH_Huks_BuildParamSet(&param_set).errorCode != OH_HUKS_SUCCESS) {
        OH_Huks_FreeParamSet(&param_set);
        return false;
    }

    uint8_t handle_buf[64] = {};
    OH_Huks_Blob handle = make_blob(handle_buf, sizeof(handle_buf));
    OH_Huks_Result res = OH_Huks_InitSession(&alias, param_set, &handle, nullptr);
    if (res.errorCode != OH_HUKS_SUCCESS) {
        OH_LOG_ERROR(LOG_APP, "HUKS encrypt init failed: %{public}d", res.errorCode);
        OH_Huks_FreeParamSet(&param_set);
        return false;
    }

    std::vector<uint8_t> cipher_and_tag(plain_len + kTagLen + 32, 0);
    OH_Huks_Blob in_data = make_blob(plain, plain_len);
    OH_Huks_Blob out_data = make_blob(cipher_and_tag.data(), cipher_and_tag.size());
    res = OH_Huks_FinishSession(&handle, param_set, &in_data, &out_data);
    OH_Huks_FreeParamSet(&param_set);
    if (res.errorCode != OH_HUKS_SUCCESS) {
        OH_Huks_AbortSession(&handle, nullptr);
        OH_LOG_ERROR(LOG_APP, "HUKS encrypt finish failed: %{public}d", res.errorCode);
        return false;
    }

    out_envelope.clear();
    out_envelope.reserve(1 + kNonceLen + out_data.size);
    out_envelope.push_back(kEnvelopeVersion);
    out_envelope.insert(out_envelope.end(), nonce, nonce + kNonceLen);
    out_envelope.insert(out_envelope.end(), cipher_and_tag.data(), cipher_and_tag.data() + out_data.size);
    return true;
}

bool huks_decrypt(const char* key, const std::vector<uint8_t>& envelope, std::vector<uint8_t>& out_plain) {
    if (envelope.size() < 1 + kNonceLen + kTagLen || envelope[0] != kEnvelopeVersion) {
        return false;
    }
    if (!ensure_master_key()) {
        return false;
    }
    const uint8_t* nonce = envelope.data() + 1;
    const uint8_t* payload = envelope.data() + 1 + kNonceLen;
    size_t payload_len = envelope.size() - 1 - kNonceLen;
    size_t cipher_len = payload_len - kTagLen;
    const uint8_t* tag = payload + cipher_len;

    OH_Huks_Blob alias = make_blob(kKeyAlias, std::strlen(kKeyAlias));
    OH_Huks_Param params[] = {
        { .tag = OH_HUKS_TAG_ALGORITHM, .uint32Param = OH_HUKS_ALG_AES },
        { .tag = OH_HUKS_TAG_PURPOSE, .uint32Param = OH_HUKS_KEY_PURPOSE_DECRYPT },
        { .tag = OH_HUKS_TAG_KEY_SIZE, .uint32Param = OH_HUKS_AES_KEY_SIZE_256 },
        { .tag = OH_HUKS_TAG_BLOCK_MODE, .uint32Param = OH_HUKS_MODE_GCM },
        { .tag = OH_HUKS_TAG_PADDING, .uint32Param = OH_HUKS_PADDING_NONE },
        { .tag = OH_HUKS_TAG_DIGEST, .uint32Param = OH_HUKS_DIGEST_NONE },
        { .tag = OH_HUKS_TAG_NONCE, .blob = make_blob(nonce, kNonceLen) },
        { .tag = OH_HUKS_TAG_ASSOCIATED_DATA, .blob = make_blob(key, std::strlen(key)) },
        { .tag = OH_HUKS_TAG_AE_TAG, .blob = make_blob(tag, kTagLen) },
        { .tag = OH_HUKS_TAG_AUTH_STORAGE_LEVEL, .uint32Param = OH_HUKS_AUTH_STORAGE_LEVEL_DE },
    };

    OH_Huks_ParamSet* param_set = nullptr;
    if (OH_Huks_InitParamSet(&param_set).errorCode != OH_HUKS_SUCCESS) {
        return false;
    }
    if (OH_Huks_AddParams(param_set, params, sizeof(params) / sizeof(params[0])).errorCode != OH_HUKS_SUCCESS ||
        OH_Huks_BuildParamSet(&param_set).errorCode != OH_HUKS_SUCCESS) {
        OH_Huks_FreeParamSet(&param_set);
        return false;
    }

    uint8_t handle_buf[64] = {};
    OH_Huks_Blob handle = make_blob(handle_buf, sizeof(handle_buf));
    OH_Huks_Result res = OH_Huks_InitSession(&alias, param_set, &handle, nullptr);
    if (res.errorCode != OH_HUKS_SUCCESS) {
        OH_LOG_ERROR(LOG_APP, "HUKS decrypt init failed: %{public}d", res.errorCode);
        OH_Huks_FreeParamSet(&param_set);
        return false;
    }

    out_plain.assign(cipher_len + 16, 0);
    OH_Huks_Blob in_data = make_blob(payload, cipher_len);
    OH_Huks_Blob out_data = make_blob(out_plain.data(), out_plain.size());
    res = OH_Huks_FinishSession(&handle, param_set, &in_data, &out_data);
    OH_Huks_FreeParamSet(&param_set);
    if (res.errorCode != OH_HUKS_SUCCESS) {
        OH_LOG_ERROR(LOG_APP, "HUKS decrypt finish failed: %{public}d", res.errorCode);
        OH_Huks_AbortSession(&handle, nullptr);
        secure_zero(out_plain.data(), out_plain.size());
        out_plain.clear();
        return false;
    }
    out_plain.resize(out_data.size);
    return true;
}

bool atomic_write_file(const std::string& path, const std::vector<uint8_t>& data) {
    std::string tmp = path + ".tmp";
    int fd = open(tmp.c_str(), O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    if (fd < 0) {
        return false;
    }
    size_t written = 0;
    while (written < data.size()) {
        ssize_t n = write(fd, data.data() + written, data.size() - written);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            close(fd);
            unlink(tmp.c_str());
            return false;
        }
        written += static_cast<size_t>(n);
    }
    fsync(fd);
    close(fd);
    if (rename(tmp.c_str(), path.c_str()) != 0) {
        unlink(tmp.c_str());
        return false;
    }
    return true;
}

bool read_file_bytes(const std::string& path, std::vector<uint8_t>& out, bool& not_found) {
    not_found = false;
    int fd = open(path.c_str(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        if (errno == ENOENT) {
            not_found = true;
        }
        return false;
    }
    struct stat st = {};
    if (fstat(fd, &st) != 0 || st.st_size < 0 || static_cast<size_t>(st.st_size) > kMaxSecretBytes + 128) {
        close(fd);
        return false;
    }
    out.resize(static_cast<size_t>(st.st_size));
    size_t got = 0;
    while (got < out.size()) {
        ssize_t n = read(fd, out.data() + got, out.size() - got);
        if (n <= 0) {
            if (n < 0 && errno == EINTR) {
                continue;
            }
            close(fd);
            return false;
        }
        got += static_cast<size_t>(n);
    }
    close(fd);
    return true;
}

}  // namespace

void vault_init(const std::string& files_dir) {
    std::lock_guard<std::mutex> lock(g_vault_mutex);
    g_vault_dir = files_dir + "/vault";
    mkdir(g_vault_dir.c_str(), 0700);
}

int32_t vault_load_c(const char* key, uint8_t** out_ptr, size_t* out_len) {
    if (out_ptr == nullptr || out_len == nullptr || !valid_key_name(key)) {
        return -1;
    }
    *out_ptr = nullptr;
    *out_len = 0;

    std::lock_guard<std::mutex> lock(g_vault_mutex);
    if (g_vault_dir.empty()) {
        return -1;
    }
    std::vector<uint8_t> envelope;
    bool not_found = false;
    if (!read_file_bytes(file_path_for(key), envelope, not_found)) {
        return not_found ? 0 : -1;
    }
    std::vector<uint8_t> plain;
    if (!huks_decrypt(key, envelope, plain)) {
        return -1;
    }
    if (plain.empty()) {
        return 0;
    }
    uint8_t* copy = static_cast<uint8_t*>(std::malloc(plain.size()));
    if (copy == nullptr) {
        secure_zero(plain.data(), plain.size());
        return -1;
    }
    std::memcpy(copy, plain.data(), plain.size());
    *out_ptr = copy;
    *out_len = plain.size();
    secure_zero(plain.data(), plain.size());
    return 1;
}

int32_t vault_store_c(const char* key, const uint8_t* data, size_t len) {
    if (!valid_key_name(key) || len > kMaxSecretBytes || (data == nullptr && len > 0)) {
        return -1;
    }
    std::lock_guard<std::mutex> lock(g_vault_mutex);
    if (g_vault_dir.empty()) {
        return -1;
    }
    std::vector<uint8_t> envelope;
    if (!huks_encrypt(key, data, len, envelope)) {
        return -1;
    }
    return atomic_write_file(file_path_for(key), envelope) ? 0 : -1;
}

int32_t vault_remove_c(const char* key) {
    if (!valid_key_name(key)) {
        return -1;
    }
    std::lock_guard<std::mutex> lock(g_vault_mutex);
    if (g_vault_dir.empty()) {
        return -1;
    }
    std::string path = file_path_for(key);
    if (unlink(path.c_str()) != 0 && errno != ENOENT) {
        return -1;
    }
    return 0;
}

void vault_free_c(uint8_t* ptr, size_t len) {
    if (ptr != nullptr) {
        secure_zero(ptr, len);
        std::free(ptr);
    }
}

}  // namespace simple_live
