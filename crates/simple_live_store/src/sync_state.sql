-- 统一双向同步所需的本地状态、墓碑和抑制开关。幂等执行，保留已有 v1 数据。
CREATE TABLE IF NOT EXISTS sync_suppress (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    active INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT OR IGNORE INTO sync_suppress(id, active) VALUES(1, 0);

CREATE TABLE IF NOT EXISTS sync_state (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    device_id TEXT NOT NULL,
    clock_ms INTEGER NOT NULL DEFAULT 0,
    history_cleared_at INTEGER NOT NULL DEFAULT 0,
    local_change_seq INTEGER NOT NULL DEFAULT 0,
    last_sync_at INTEGER NOT NULL DEFAULT 0,
    last_sync_source TEXT NOT NULL DEFAULT '',
    last_sync_summary TEXT NOT NULL DEFAULT ''
) STRICT;
INSERT OR IGNORE INTO sync_state(id, device_id, clock_ms)
VALUES(1, lower(hex(randomblob(8))), CAST(unixepoch('subsec') * 1000 AS INTEGER));

CREATE TABLE IF NOT EXISTS sync_tombstones (
    kind TEXT NOT NULL,
    item_key TEXT NOT NULL,
    deleted_at INTEGER NOT NULL,
    PRIMARY KEY(kind, item_key)
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS sync_tombstones_time ON sync_tombstones(deleted_at);

CREATE TABLE IF NOT EXISTS sync_keyword_meta (
    word TEXT PRIMARY KEY,
    updated_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS sync_meta_undo (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    created_at INTEGER NOT NULL,
    source TEXT NOT NULL,
    summary TEXT NOT NULL,
    history_cleared_at INTEGER NOT NULL,
    tombstones_json TEXT NOT NULL,
    keyword_meta_json TEXT NOT NULL
) STRICT;

-- 触发器均检查 sync_suppress.active = 0，避免同步写入或撤销制造虚假墓碑和自动同步循环。
CREATE TRIGGER IF NOT EXISTS sync_fav_insert AFTER INSERT ON favorites
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    UPDATE favorites
    SET updated_at = CASE WHEN NEW.updated_at = 0 THEN (SELECT clock_ms FROM sync_state WHERE id = 1) ELSE NEW.updated_at END,
        tag_updated_at = CASE WHEN NEW.tag_updated_at = 0 THEN (SELECT clock_ms FROM sync_state WHERE id = 1) ELSE NEW.tag_updated_at END
    WHERE seq = NEW.seq AND (NEW.updated_at = 0 OR NEW.tag_updated_at = 0);
    DELETE FROM sync_tombstones WHERE kind = 'favorite' AND item_key = NEW.site || '_' || NEW.room_id;
END;

CREATE TRIGGER IF NOT EXISTS sync_fav_update AFTER UPDATE OF anchor, avatar ON favorites
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
     AND (OLD.anchor != NEW.anchor OR OLD.avatar != NEW.avatar)
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    UPDATE favorites
    SET updated_at = (SELECT clock_ms FROM sync_state WHERE id = 1)
    WHERE seq = NEW.seq;
END;

CREATE TRIGGER IF NOT EXISTS sync_fav_delete AFTER DELETE ON favorites
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    INSERT INTO sync_tombstones(kind, item_key, deleted_at)
    VALUES('favorite', OLD.site || '_' || OLD.room_id, (SELECT clock_ms FROM sync_state WHERE id = 1))
    ON CONFLICT(kind, item_key) DO UPDATE SET deleted_at = excluded.deleted_at;
END;

CREATE TRIGGER IF NOT EXISTS sync_tag_insert AFTER INSERT ON favorite_tags
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    DELETE FROM sync_tombstones WHERE kind = 'tag' AND item_key = NEW.tag;
END;

CREATE TRIGGER IF NOT EXISTS sync_tag_rename AFTER UPDATE OF tag ON favorite_tags
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0 AND OLD.tag != NEW.tag
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    UPDATE favorite_tags
    SET updated_at = (SELECT clock_ms FROM sync_state WHERE id = 1)
    WHERE seq = NEW.seq;
    INSERT INTO sync_tombstones(kind, item_key, deleted_at)
    VALUES('tag', OLD.tag, (SELECT clock_ms FROM sync_state WHERE id = 1))
    ON CONFLICT(kind, item_key) DO UPDATE SET deleted_at = excluded.deleted_at;
    DELETE FROM sync_tombstones WHERE kind = 'tag' AND item_key = NEW.tag;
END;

CREATE TRIGGER IF NOT EXISTS sync_tag_delete AFTER DELETE ON favorite_tags
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    INSERT INTO sync_tombstones(kind, item_key, deleted_at)
    VALUES('tag', OLD.tag, (SELECT clock_ms FROM sync_state WHERE id = 1))
    ON CONFLICT(kind, item_key) DO UPDATE SET deleted_at = excluded.deleted_at;
END;

CREATE TRIGGER IF NOT EXISTS sync_member_insert AFTER INSERT ON favorite_members
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    UPDATE favorites
    SET tag_updated_at = (SELECT clock_ms FROM sync_state WHERE id = 1)
    WHERE site || '_' || room_id = NEW.user_id;
END;

CREATE TRIGGER IF NOT EXISTS sync_member_update AFTER UPDATE OF tag ON favorite_members
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0 AND OLD.tag != NEW.tag
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    UPDATE favorites
    SET tag_updated_at = (SELECT clock_ms FROM sync_state WHERE id = 1)
    WHERE site || '_' || room_id = NEW.user_id;
END;

CREATE TRIGGER IF NOT EXISTS sync_member_delete AFTER DELETE ON favorite_members
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    UPDATE favorites
    SET tag_updated_at = (SELECT clock_ms FROM sync_state WHERE id = 1)
    WHERE site || '_' || room_id = OLD.user_id;
END;

CREATE TRIGGER IF NOT EXISTS sync_history_insert AFTER INSERT ON history
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    DELETE FROM sync_tombstones WHERE kind = 'history' AND item_key = NEW.site || '_' || NEW.room_id;
END;

CREATE TRIGGER IF NOT EXISTS sync_history_update AFTER UPDATE OF watched_at, anchor, avatar ON history
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
     AND (OLD.watched_at != NEW.watched_at OR OLD.anchor != NEW.anchor OR OLD.avatar != NEW.avatar)
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    DELETE FROM sync_tombstones WHERE kind = 'history' AND item_key = NEW.site || '_' || NEW.room_id;
END;

CREATE TRIGGER IF NOT EXISTS sync_history_delete AFTER DELETE ON history
WHEN (SELECT active FROM sync_suppress WHERE id = 1) = 0
BEGIN
    UPDATE sync_state
    SET clock_ms = max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1),
        local_change_seq = local_change_seq + 1
    WHERE id = 1;
    INSERT INTO sync_tombstones(kind, item_key, deleted_at)
    VALUES('history', OLD.site || '_' || OLD.room_id, (SELECT clock_ms FROM sync_state WHERE id = 1))
    ON CONFLICT(kind, item_key) DO UPDATE SET deleted_at = excluded.deleted_at;
END;
