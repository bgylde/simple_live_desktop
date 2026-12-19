-- 关注与标签可通过两个独立 HTTP 请求到达。允许先收到标签，再补齐对应关注。
CREATE TABLE IF NOT EXISTS favorite_tags (
    seq INTEGER PRIMARY KEY,
    id TEXT UNIQUE NOT NULL DEFAULT (lower(hex(randomblob(16)))),
    tag TEXT UNIQUE NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS favorite_members (
    seq INTEGER PRIMARY KEY,
    user_id TEXT UNIQUE NOT NULL,
    tag TEXT NOT NULL REFERENCES favorite_tags(tag) ON UPDATE CASCADE ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS favorite_members_tag ON favorite_members(tag);

-- 标签和关注共用最近一次撤销。快照只在确认后生效，后续取消关注或重新关注的键不回填。
CREATE TABLE IF NOT EXISTS undo_tags AS SELECT * FROM favorite_tags WHERE 0;
CREATE TABLE IF NOT EXISTS undo_members AS SELECT * FROM favorite_members WHERE 0;
CREATE UNIQUE INDEX IF NOT EXISTS undo_members_id ON undo_members(user_id);
CREATE TABLE IF NOT EXISTS undo_tags_ready (
    id INTEGER PRIMARY KEY CHECK(id = 1), changes INTEGER NOT NULL
) STRICT;

CREATE TRIGGER IF NOT EXISTS favorite_added_at AFTER INSERT ON favorites
BEGIN
    UPDATE favorites SET added_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
      WHERE seq=NEW.seq AND NEW.added_at='';
    DELETE FROM undo_members WHERE user_id=NEW.site||'_'||NEW.room_id
      AND EXISTS(SELECT 1 FROM undo_tags_ready);
END;
CREATE TRIGGER IF NOT EXISTS favorite_remove_tag AFTER DELETE ON favorites
BEGIN
    DELETE FROM favorite_members WHERE user_id=OLD.site||'_'||OLD.room_id;
    DELETE FROM undo_members WHERE user_id=OLD.site||'_'||OLD.room_id
      AND EXISTS(SELECT 1 FROM undo_tags_ready);
END;
CREATE TRIGGER IF NOT EXISTS favorite_rekey_tag AFTER UPDATE OF site,room_id ON favorites
BEGIN
    UPDATE favorite_members SET user_id=NEW.site||'_'||NEW.room_id WHERE user_id=OLD.site||'_'||OLD.room_id;
    UPDATE undo_members SET user_id=NEW.site||'_'||NEW.room_id WHERE user_id=OLD.site||'_'||OLD.room_id;
END;
