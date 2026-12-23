//! 设置页和播放窗口共用一条偏好记录。写事务内只合并各自实际修改的字段。
use crate::{
    MAX_KEYWORDS, PREFERENCE_BYTES, PREFERENCES, Store, exchange::set_words, read_keywords,
    valid_keyword,
};
use anyhow::{Result, ensure};
use rusqlite::{Transaction, TransactionBehavior};
use serde_json::{Value, json};

#[cfg(test)]
mod tests;

/// 两种结果均已提交事务。冲突时数据库保留先提交的屏蔽词。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerSave {
    Saved,
    KeywordConflict,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlayerDefaults {
    pub decoder: &'static str,
    pub font_size: u16,
    pub limit: u16,
    pub keep_super_chat: bool,
    pub keywords: Vec<String>,
    pub danmaku: bool,
}

impl Default for PlayerDefaults {
    fn default() -> Self {
        Self {
            decoder: "auto",
            font_size: 14,
            limit: 200,
            keep_super_chat: true,
            keywords: Vec::new(),
            danmaku: true,
        }
    }
}

impl PlayerDefaults {
    /// 单个字段损坏不影响其他偏好。旧版单个 keyword 沿用同步模块的兼容规则。
    pub fn from_value(value: &Value) -> Self {
        let fallback = Self::default();
        let number = |key: &str, min: u16, max: u16, default: u16| {
            value[key]
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .filter(|n| (min..=max).contains(n))
                .unwrap_or(default)
        };
        Self {
            decoder: match value["decoder"].as_str() {
                Some("hardware") => "hardware",
                Some("software") => "software",
                _ => fallback.decoder,
            },
            font_size: number("font_size", 10, 64, fallback.font_size),
            limit: number("limit", 40, 1000, fallback.limit),
            keep_super_chat: value["keep_super_chat"]
                .as_bool()
                .unwrap_or(fallback.keep_super_chat),
            keywords: read_keywords(value),
            danmaku: value["danmaku"]["enabled"]
                .as_bool()
                .unwrap_or(fallback.danmaku),
        }
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.decoder, "auto" | "hardware" | "software"),
            "无效的解码模式"
        );
        ensure!((10..=64).contains(&self.font_size), "互动字号应为 10 至 64");
        ensure!(
            (40..=1000).contains(&self.limit),
            "互动清理条数应为 40 至 1000"
        );
        ensure!(self.keywords.len() <= MAX_KEYWORDS, "屏蔽词数量超过上限");
        for (i, word) in self.keywords.iter().enumerate() {
            ensure!(
                valid_keyword(word) && word.trim() == word && !self.keywords[..i].contains(word),
                "无效或重复的屏蔽词"
            );
        }
        Ok(())
    }
}

fn changed<T: Eq>(before: &T, after: &T, fresh: &T) -> Result<bool> {
    if before == after {
        return Ok(false);
    }
    ensure!(
        before == fresh || after == fresh,
        "其他窗口已修改同一项播放设置，请刷新后重试"
    );
    Ok(true)
}

fn overlay(value: &mut Value) -> &mut Value {
    if !value["danmaku"].is_object() {
        value["danmaku"] = json!({});
    }
    &mut value["danmaku"]
}

// 兼容旧播放窗未设置的可选字段。新写入不接受会在读取时被截断的数值或词表。
fn validate_snapshot(value: &Value) -> Result<PlayerDefaults> {
    let prefs = PlayerDefaults::from_value(value);
    ensure!(
        (value["decoder"].is_null() || value["decoder"] == prefs.decoder)
            && (value["font_size"].is_null() || value["font_size"] == prefs.font_size)
            && (value["limit"].is_null() || value["limit"] == prefs.limit)
            && value.get("keep_super_chat").is_none_or(Value::is_boolean)
            && value
                .get("danmaku")
                .is_none_or(|d| d.is_object() && d.get("enabled").is_none_or(Value::is_boolean)),
        "无效的播放设置"
    );
    if let Some(words) = value.get("keywords") {
        ensure!(words == &json!(prefs.keywords), "无效或重复的屏蔽词");
    } else if let Some(word) = value.get("keyword").filter(|v| !v.is_null()) {
        ensure!(
            word.as_str()
                .is_some_and(|w| w.is_empty() || valid_keyword(w)),
            "无效的屏蔽词"
        );
    }
    Ok(prefs)
}

impl Store {
    /// 调用者在同一事务中读取旧版总开关和新偏好。数据库错误不按缺省值处理。
    fn current_player_settings(&self) -> Result<(Value, PlayerDefaults)> {
        let value = self
            .setting(PREFERENCES)?
            .filter(|s| s.len() <= PREFERENCE_BYTES)
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let mut prefs = PlayerDefaults::from_value(&value);
        if self.setting("danmaku")?.as_deref() == Some("0") {
            prefs.danmaku = false;
        }
        Ok((value, prefs))
    }

    fn write_player_settings(&self, value: &Value) -> Result<()> {
        let raw = serde_json::to_string(value)?;
        ensure!(raw.len() <= PREFERENCE_BYTES, "播放设置过大");
        self.set_setting(PREFERENCES, &raw)
    }

    pub fn player_defaults(&self) -> Result<PlayerDefaults> {
        let tx = self.db.unchecked_transaction()?;
        let (_, prefs) = self.current_player_settings()?;
        tx.commit()?;
        Ok(prefs)
    }

    /// 设置页一次提交中的任一项冲突都会回滚。其他窗口修改的无关项一并返回给 UI。
    pub fn edit_player_defaults(
        &self,
        before: &PlayerDefaults,
        after: &PlayerDefaults,
    ) -> Result<PlayerDefaults> {
        after.validate()?;
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let (mut value, fresh) = self.current_player_settings()?;
        if changed(&before.decoder, &after.decoder, &fresh.decoder)? {
            value["decoder"] = json!(after.decoder);
        }
        if changed(&before.font_size, &after.font_size, &fresh.font_size)? {
            value["font_size"] = json!(after.font_size);
        }
        if changed(&before.limit, &after.limit, &fresh.limit)? {
            value["limit"] = json!(after.limit);
        }
        if changed(
            &before.keep_super_chat,
            &after.keep_super_chat,
            &fresh.keep_super_chat,
        )? {
            value["keep_super_chat"] = json!(after.keep_super_chat);
        }
        let kw_changed = changed(&before.keywords, &after.keywords, &fresh.keywords)?;
        if kw_changed {
            set_words(&mut value, &after.keywords);
        }
        if changed(&before.danmaku, &after.danmaku, &fresh.danmaku)? {
            // 显式改动后彻底交给新版字段，不能留下一个压过用户选择的旧开关。
            self.set_setting("danmaku", "1")?;
            overlay(&mut value)["enabled"] = json!(after.danmaku);
        }
        if before != after {
            self.write_player_settings(&value)?;
        }
        if kw_changed {
            crate::sync_state::record_keyword_diff(&tx, &fresh.keywords, &after.keywords)?;
        }
        let mut merged = PlayerDefaults::from_value(&value);
        if before.danmaku == after.danmaku {
            merged.danmaku = fresh.danmaku;
        }
        tx.commit()?;
        Ok(merged)
    }

    /// 兼容只提供修改项的调用方，继续以错误报告词表冲突。
    pub fn save_player_settings(&self, value: Value, initial: &PlayerDefaults) -> Result<()> {
        let result = self.save_player_snapshot(value, initial, &Value::Null)?;
        ensure!(
            result == PlayerSave::Saved,
            "其他窗口已更新屏蔽词，保留已提交词表"
        );
        Ok(())
    }

    /// 进房和退出快照都使用窗口的实际值。未改动的项只填补缺省值，不覆盖其他
    /// 窗口已保存的音量、侧栏宽度和各个弹幕样式字段。设置页共享项另比较 initial。
    pub fn save_player_snapshot(
        &self,
        value: Value,
        initial: &PlayerDefaults,
        opened: &Value,
    ) -> Result<PlayerSave> {
        let Some(patch) = value.as_object() else {
            anyhow::bail!("无效的播放设置");
        };
        let incoming = validate_snapshot(&value)?;
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let (mut row, fresh) = self.current_player_settings()?;
        let mut conflict = false;
        let mut saved_keywords: Option<Vec<String>> = None;
        if patch.contains_key("keywords") || patch.contains_key("keyword") {
            let words = incoming.keywords;
            if fresh.keywords == initial.keywords {
                if words != fresh.keywords {
                    saved_keywords = Some(words.clone());
                }
                set_words(&mut row, &words);
            } else {
                conflict = words != initial.keywords && words != fresh.keywords;
            }
        }
        for (key, item) in patch {
            match key.as_str() {
                "keyword" | "keywords" => {}
                "decoder" if item.is_null() || fresh.decoder != initial.decoder => {}
                "font_size" if item.is_null() || fresh.font_size != initial.font_size => {}
                "limit" if item.is_null() || fresh.limit != initial.limit => {}
                "keep_super_chat" if fresh.keep_super_chat != initial.keep_super_chat => {}
                "danmaku" => {
                    let Some(fields) = item.as_object() else {
                        anyhow::bail!("无效的弹幕设置");
                    };
                    for (field, data) in fields {
                        let apply = if field == "enabled" {
                            fresh.danmaku == initial.danmaku
                        } else {
                            row[key][field].is_null() || opened[key].get(field) != Some(data)
                        };
                        if apply {
                            overlay(&mut row)[field] = data.clone();
                        }
                    }
                }
                _ if !row[key].is_null() && opened.get(key) == Some(item) => {}
                _ => row[key] = item.clone(),
            }
        }
        self.write_player_settings(&row)?;
        if let Some(after_words) = saved_keywords {
            crate::sync_state::record_keyword_diff(&tx, &fresh.keywords, &after_words)?;
        }
        tx.commit()?;
        Ok(if conflict {
            PlayerSave::KeywordConflict
        } else {
            PlayerSave::Saved
        })
    }
}
