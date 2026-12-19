-- 可在已有 v1 客户端库上重复执行。记录改变分页边界的写入，包括其他窗口、同步和导入。
-- 计数更新随原事务一起提交或回滚。观看历史、设置和昵称更新不应打断关注检查。
CREATE TABLE IF NOT EXISTS favorite_version (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    version INTEGER NOT NULL
) STRICT;
INSERT OR IGNORE INTO favorite_version VALUES(1, 0);

CREATE TRIGGER IF NOT EXISTS favorite_added AFTER INSERT ON favorites
BEGIN
    UPDATE favorite_version SET version = version + 1;
END;
CREATE TRIGGER IF NOT EXISTS favorite_removed AFTER DELETE ON favorites
BEGIN
    UPDATE favorite_version SET version = version + 1;
END;
CREATE TRIGGER IF NOT EXISTS favorite_rekeyed AFTER UPDATE OF seq,site,room_id ON favorites
BEGIN
    UPDATE favorite_version SET version = version + 1;
END;
