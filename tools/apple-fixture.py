"""Serve the Android synthetic HLS sample to an iOS Simulator on this computer."""
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def load():
    folder = Path(__file__).resolve().parents[1] / "target/android"
    expected = {}
    for line in (folder / "demo.sha256").read_text(encoding="ascii").splitlines():
        digest, filename = line.split("  ", 1)
        expected[filename] = digest
    files = {}
    for filename in ["demo.m3u8"] + [f"demo{i:02}.ts" for i in range(12)]:
        data = (folder / "demo" / filename).read_bytes()
        if sha256(data).hexdigest() != expected[filename]:
            raise ValueError("样例校验失败，请重新运行 tools/android-fixtures.py")
        files["/" + filename] = data
    return files


class Sample(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_HEAD(self):
        data = self.server.files.get(self.path)
        if data is None:
            self.send_error(404)
            return None
        self.send_response(200)
        mime = "application/vnd.apple.mpegurl" if self.path.endswith(".m3u8") else "video/mp2t"
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        return data

    def do_GET(self):
        data = self.do_HEAD()
        if data is not None:
            self.wfile.write(data)


if __name__ == "__main__":
    files = load()
    with ThreadingHTTPServer(("127.0.0.1", 8765), Sample) as server:
        server.files = files
        print("已开启模拟器回环样例，按 Ctrl+C 关闭")
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
