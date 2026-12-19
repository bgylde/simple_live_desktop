// 仅依赖 Windows 自带 DLL。静态 CRT，先校验，再启动动态链接的播放器。
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <bcrypt.h>
#include <chrono>
#include <cstdio>
#include <string>

struct FileEntry { const wchar_t* name; const wchar_t* sha; };
static constexpr FileEntry payload[] = {
#include "payload.inc"
};

static int error(bool interactive, const wchar_t* problem, const wchar_t* name) {
    std::wstring text = std::wstring(L"simple_live_desktop: ") + problem + L": " + name +
        L"\nPlease reinstall or extract the complete Windows x64 ZIP again.";
    fwprintf(stderr, L"%ls\n", text.c_str());
    if (interactive) MessageBoxW(nullptr, (text + L"\n请重新安装，或完整解压 Windows x64 版本。").c_str(),
                                 L"simple_live_desktop 启动失败", MB_ICONERROR | MB_OK);
    return 8;
}

static bool matches(HANDLE file, const wchar_t* expected) {
    BCRYPT_HASH_HANDLE hash = nullptr;
    if (BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &hash, nullptr, 0, nullptr, 0, 0) < 0)
        return false;
    BYTE data[65536], sha[32];
    DWORD bytes = 0;
    bool ok = false;
    while (ReadFile(file, data, sizeof(data), &bytes, nullptr)) {
        if (!bytes) {
            ok = BCryptFinishHash(hash, sha, sizeof(sha), 0) >= 0;
            break;
        }
        if (BCryptHashData(hash, data, bytes, 0) < 0) break;
    }
    BCryptDestroyHash(hash);
    if (!ok) return false;
    constexpr wchar_t hex[] = L"0123456789ABCDEF";
    for (BYTE byte : sha) {
        if (*expected++ != hex[byte >> 4] || *expected++ != hex[byte & 15]) return false;
    }
    return *expected == 0;
}

int wmain(int argc, wchar_t**) {
    const auto output = GetStdHandle(STD_OUTPUT_HANDLE);
    const auto errors = GetStdHandle(STD_ERROR_HANDLE);
    const auto redirected = [](HANDLE h) {
        if (!h || h == INVALID_HANDLE_VALUE) return false;
        const auto type = GetFileType(h);
        return type == FILE_TYPE_PIPE || type == FILE_TYPE_DISK;
    };
    const bool interactive = argc == 1 && !redirected(errors);
    // 仅在测试显式请求且 stderr 已重定向时报告耗时。不记录参数、文件名或用户目录。
    wchar_t trace[2]{};
    const bool timings = redirected(errors) &&
        GetEnvironmentVariableW(L"SIMPLE_LIVE_DESKTOP_LAUNCH_TIMINGS", trace, _countof(trace)) == 1 &&
        trace[0] == L'1';
    using Clock = std::chrono::steady_clock;
    const auto verify_start = timings ? Clock::now() : Clock::time_point{};
    wchar_t name[32768];
    const DWORD n = GetModuleFileNameW(nullptr, name, _countof(name));
    if (!n || n == _countof(name)) return error(interactive, L"Path error", L"simple_live_desktop.exe");
    std::wstring folder(name);
    folder.resize(folder.find_last_of(L"\\") + 1);
    HANDLE files[_countof(payload)]{};
    for (size_t i = 0; i < _countof(payload); ++i) {
        auto path = folder + payload[i].name;
        files[i] = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING,
                               FILE_FLAG_SEQUENTIAL_SCAN, nullptr);
        if (files[i] == INVALID_HANDLE_VALUE)
            return error(interactive, L"Missing or unreadable file", payload[i].name);
        if (!matches(files[i], payload[i].sha))
            return error(interactive, L"SHA256 mismatch", payload[i].name);
    }
    // 沿用原始参数的 UTF-16 引号与转义，包括含空格的路径。不经过 shell，也不打印输入。
    const auto verified = timings ? Clock::now() : Clock::time_point{};
    constexpr auto binary = L"simple_live_desktop-cli.exe";
    constexpr DWORD flags = CREATE_NO_WINDOW;
    const auto exe = folder + binary;
    std::wstring command = L"\"" + exe + L"\"";
    auto tail = GetCommandLineW();
    bool quoted = false;
    while (*tail && (quoted || (*tail != L' ' && *tail != L'\t'))) {
        if (*tail == L'"') quoted = !quoted;
        ++tail;
    }
    command += tail;
    SetDllDirectoryW(L"");
    const DWORD len = GetWindowsDirectoryW(name, _countof(name));
    if (!len || len >= _countof(name) ||
        !SetEnvironmentVariableW(L"PATH", (std::wstring(name) + L"\\System32;" + name).c_str()))
        return error(interactive, L"Windows directory error", L"PATH");
    STARTUPINFOW startup{};
    startup.cb = sizeof(startup);
    // 双击启动没有控制台。只有调用方显式重定向时，才将可继承的流转交子进程。
    HANDLE null_stream = INVALID_HANDLE_VALUE;
    if (redirected(output) || redirected(errors)) {
        SECURITY_ATTRIBUTES attrs{sizeof(SECURITY_ATTRIBUTES), nullptr, TRUE};
        null_stream = CreateFileW(L"NUL", GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE, &attrs, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
        if (null_stream == INVALID_HANDLE_VALUE) return error(false, L"Cannot open", L"NUL");
        startup.dwFlags |= STARTF_USESTDHANDLES;
        startup.hStdInput = null_stream;
        startup.hStdOutput = redirected(output) ? output : null_stream;
        startup.hStdError = redirected(errors) ? errors : null_stream;
    }
    const auto creating = timings ? Clock::now() : Clock::time_point{};
    PROCESS_INFORMATION process{};
    if (!CreateProcessW(exe.c_str(), command.data(), nullptr, nullptr, TRUE, flags, nullptr,
                        nullptr, &startup, &process))
        return error(interactive, L"Could not launch", binary);
    const auto created = timings ? Clock::now() : Clock::time_point{};
    if (null_stream != INVALID_HANDLE_VALUE) CloseHandle(null_stream);
    for (auto file : files) CloseHandle(file);
    CloseHandle(process.hThread);
    if (timings) {
        const auto us = [](Clock::duration elapsed) {
            return std::chrono::duration_cast<std::chrono::microseconds>(elapsed).count();
        };
        fprintf(stderr, "launcher_verify_us=%lld launcher_prepare_us=%lld launcher_create_us=%lld\n",
                us(verified - verify_start), us(creating - verified), us(created - creating));
    }
    WaitForSingleObject(process.hProcess, INFINITE);
    DWORD code = 8;
    GetExitCodeProcess(process.hProcess, &code);
    CloseHandle(process.hProcess);
    if (interactive && code != 0) {
        // 不把数据库路径、用户输入或子进程的原始诊断转发到弹窗。
        const auto title = L"simple_live_desktop 桌面程序异常退出（退出码 " + std::to_wstring(code) + L"）";
        MessageBoxW(nullptr,
            L"请确认本地数据目录可写，并检查显卡驱动是否支持 D3D11。\n\n"
            L"如需查看详细错误，请在应用目录打开终端，运行 .\\simple_live_desktop-cli.exe。",
            title.c_str(), MB_ICONERROR | MB_OK);
    }
    return static_cast<int>(code);
}
