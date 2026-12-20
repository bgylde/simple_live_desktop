"use strict";
const assert = require("node:assert/strict");
const path = require("node:path");
const { once } = require("node:events");
const { Worker, isMainThread, parentPort, workerData } = require("node:worker_threads");
const dir = process.argv[2];
const api = require(path.join(dir, "slh.node"));
const { coreApiVersion, batches: vectors } = require(path.join(dir, "vectors.json"));
const invalid = 2, tooLong = 5, notFound = 6, cancelled = 7, closed = 8, busy = 9;
const matches = code => error => code === error;

// V1 测试设备为小端，整批内容来自 ArrayBuffer 自己的副本。
function decode(buffer) {
    const view = new DataView(buffer);
    const get = offset => view.getUint32(offset, true);
    const count = get(8), textBytes = get(16);
    assert.equal(get(0), 1);
    assert.equal(get(4), 16);
    assert.ok(count > 0 && count <= 64);
    assert.equal(get(12), count * 16);
    assert.equal(get(20), textBytes);
    const base = 24 + 16 * count;
    assert.equal(base + textBytes, buffer.byteLength);
    const rows = [];
    const decoder = new TextDecoder("utf-8", { fatal: true });
    let end = 0;
    for (let i = 24; i < base; i += 16) {
        const size = get(i + 4);
        assert.equal(get(i), end);
        assert.ok(size <= 384 && end + size <= textBytes);
        const str = decoder.decode(new Uint8Array(buffer, base + end, size));
        rows.push([get(i + 8), get(i + 12), str]);
        end += size;
    }
    assert.equal(end, textBytes);
    return rows;
}

async function main() {
    assert.equal(api.version(), 1);
    assert.equal(api.coreApiVersion(), coreApiVersion);
    for (const id of [null, true, 123, {}, ""]) assert.throws(() => api.open(id), matches(invalid));
    assert.throws(() => api.open("🌅".repeat(96)), matches(notFound));
    assert.throws(() => api.open("🌅".repeat(97)), matches(tooLong));
    assert.throws(() => api.open("123\0"), matches(notFound));
    assert.throws(() => api.read({}, 1), matches(invalid));
    const owner = api.open("123");
    assert.deepEqual(Object.keys(owner), []);
    assert.throws(() => api.close(Object.create(owner)), matches(invalid));
    for (const q of [NaN, 1.2, 4, 2 ** 32 + 1, "1"]) {
        assert.throws(() => api.read(owner, q), matches(invalid));
    }
    const batch = api.read(owner, 1);
    assert.throws(() => api.read(owner, 2), matches(busy));
    const result = [await batch, await api.read(owner, 2), await api.read(owner, 3)];
    assert.equal(api.close(owner), 0);
    assert.deepEqual(result.map(decode), vectors);
    for (let i = 0; i < 100; ++i) {
        const old = api.open("123");
        const pending = api.read(old, 3);
        if (i % 2) {
            assert.equal(api.cancel(old), 0);
            assert.equal(api.cancel(old), 0);
            assert.throws(() => api.read(old, 1), matches(cancelled));
        }
        assert.equal(api.close(old), 0);
        assert.equal(api.close(old), 0);
        assert.throws(() => api.cancel(old), matches(closed));
        assert.throws(() => api.read(old, 2), matches(closed));
        const current = api.open("123");
        const next = api.read(current, 3);
        await assert.rejects(pending, matches(i % 2 ? cancelled : closed));
        assert.deepEqual(decode(await next), vectors[2]);
        api.close(current);
    }

    // 工作线程让原生对象随运行环境一起回收。主线程必须能重新取得全部配额。
    for (const terminate of [false, true]) {
        const worker = new Worker(__filename, { argv: [dir], workerData: { terminate } });
        if (terminate) {
            await once(worker, "message");
            await worker.terminate();
        } else {
            const [exit] = await once(worker, "exit");
            assert.equal(exit, 0);
        }
        const all = Array.from({ length: 32 }, () => api.open("123"));
        assert.throws(() => api.open("123"), matches(busy));
        assert.equal(api.coreApiVersion(), coreApiVersion);
        const results = await Promise.all(all.map(item => api.read(item, 2)));
        for (const data of results) assert.deepEqual(decode(data), vectors[1]);
        for (const item of all) api.close(item);
    }
    console.log("Node-API 宿主通过，核心 API", coreApiVersion, "与 UniFFI 一致，房间和 66 条消息一致，100 次异步关闭或取消，两轮 32 个会话配额回收");
}

if (isMainThread) {
    main().catch(error => { console.error(error); process.exitCode = 1; });
} else {
    const sessions = Array.from({ length: 32 }, () => api.open("123"));
    // 保留全部会话直到工作线程退出，覆盖未显式关闭时的析构。
    globalThis.sessions = sessions;
    for (const item of sessions) void api.read(item, 3);
    if (workerData.terminate) {
        parentPort.ref();
        parentPort.postMessage("queued");
    } else {
        parentPort.close();
    }
}
