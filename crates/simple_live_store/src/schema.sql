-- Rust 客户端专用库。注册标志 ALRS，避免将用户选取的 UWP 快照当成写入目标。
PRAGMA application_id = 0x414C5253;
PRAGMA user_version = 1;

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE import_batches (
    id INTEGER PRIMARY KEY,
    digest TEXT UNIQUE NOT NULL,
    imported_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    source_favorites INTEGER NOT NULL,
    source_history INTEGER NOT NULL,
    favorites INTEGER NOT NULL DEFAULT 0,
    history INTEGER NOT NULL DEFAULT 0,
    skipped INTEGER NOT NULL DEFAULT 0,
    issues INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE import_issues (
    batch_id INTEGER NOT NULL REFERENCES import_batches,
    source TEXT NOT NULL,
    source_id INTEGER NOT NULL,
    reason TEXT NOT NULL,
    site_name TEXT,
    room_id TEXT,
    user_name TEXT,
    photo TEXT,
    watch_time TEXT,
    PRIMARY KEY(batch_id, source, source_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE favorites (
    seq INTEGER PRIMARY KEY,
    site TEXT NOT NULL,
    room_id TEXT NOT NULL,
    title TEXT NOT NULL,
    anchor TEXT NOT NULL,
    avatar TEXT NOT NULL,
    cover TEXT NOT NULL,
    UNIQUE(site, room_id)
) STRICT;

CREATE TABLE history (
    seq INTEGER PRIMARY KEY,
    site TEXT NOT NULL,
    room_id TEXT NOT NULL,
    title TEXT NOT NULL,
    anchor TEXT NOT NULL,
    avatar TEXT NOT NULL,
    cover TEXT NOT NULL,
    watched_at TEXT NOT NULL,
    imported_by INTEGER REFERENCES import_batches,
    UNIQUE(site, room_id)
) STRICT;

-- 本机记录优先，无时区的 UWP 时间仅在导入记录之间比较。
CREATE INDEX history_order ON history((imported_by IS NULL) DESC, watched_at DESC, seq DESC);
