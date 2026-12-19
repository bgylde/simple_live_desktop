//! 从用户选择的只读 UWP settings.dat 快照提取非账号设置。
//! 只在确认时写入。预览和提交之间任一相关记录变化都使整批失效。
mod hive;
#[cfg(test)]
mod tests;

use crate::{
    MAX_KEYWORDS, PREFERENCE_BYTES, PREFERENCES, Store, exchange::set_words, read_keywords,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Transaction, TransactionBehavior};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const KEYS: &[&str] = &[
    "theme",
    "PaneDisplayMode",
    "newWindowLiveRoom",
    "MouseBack",
    "XboxMode",
    "VideoDecoder",
    "MessageFontSize",
    "PlayerRightDetailWidth",
    "PlayerVolume",
    "PlayeBrightness",
    "LiveTopMargin",
    "LiveDanmuShowBool",
    "LiveDanmuArea",
    "LiveDanmuFontZoom",
    "LiveDanmuSpeed",
    "LiveDanmuBold",
    "LiveDanmuColourful",
    "LiveDanmuStyle",
    "LiveDanmuOpacity",
    "LiveDanmuShieldWordString1",
    "LiveCleanCount",
    "KeepSuperChat",
];

const INVALID: &str = "快照包含不支持的设置值，请检查原版设置";
type Settings = BTreeMap<&'static str, String>;
type Records = BTreeMap<&'static str, Option<String>>;

/// 已丢弃未知键、账户及原始快照的设置。不要将偏好或屏蔽词写入日志。
pub struct UwpSettings(Settings);

impl UwpSettings {
    pub fn read(path: impl AsRef<Path>) -> Result<Self> {
        hive::read(path.as_ref()).map(Self)
    }
}

pub struct UwpSettingsPreview {
    before: Records,
    after: Settings,
    count: usize,
    added: usize,
}

impl UwpSettingsPreview {
    /// 可识别的原设置数量，包括已一致的项。
    pub fn fields(&self) -> usize {
        self.count
    }
    pub fn added_words(&self) -> usize {
        self.added
    }
    pub fn unchanged(&self) -> bool {
        self.after.is_empty()
    }
}

fn number(s: &str, min: f64, max: f64) -> Result<f64> {
    let n = s
        .parse::<f64>()
        .ok()
        .filter(|v| (min..=max).contains(v))
        .context(INVALID)?;
    Ok(n)
}

// SettingHelper 使用 Microsoft.Toolkit 7.1.1 的 SystemSerializer；Serialize<double>
// 调用当前区域的 ToString()。区域切换前后写入的值可以在同一文件中并存。
// 只处理旧端 double 属性，不去除分组符、不猜测多段数字，也不改 JSON 词表。
fn stored_double(s: &str, min: f64, max: f64) -> Result<f64> {
    if !s.contains([',', '\u{66b}', '\u{61c}']) {
        return number(s, min, max);
    }
    let mut normalized = s.replace("E\u{61c}-", "E-");
    if let Some((whole, fraction)) = normalized.split_once([',', '\u{66b}']) {
        ensure!(
            !whole.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit())
                && fraction.as_bytes().first().is_some_and(u8::is_ascii_digit),
            INVALID
        );
        normalized = format!("{whole}.{fraction}");
    }
    number(&normalized, min, max)
}

fn integer(s: &str, min: u16, max: u16) -> Result<u16> {
    let n = number(s, min.into(), max.into())?;
    ensure!(n.fract() == 0., INVALID);
    Ok(n as u16)
}

fn boolean(s: &str) -> Result<bool> {
    match s {
        "1" => Ok(true),
        "0" => Ok(false),
        _ if s.eq_ignore_ascii_case("true") => Ok(true),
        _ if s.eq_ignore_ascii_case("false") => Ok(false),
        _ => anyhow::bail!(INVALID),
    }
}

fn percent(s: &str, min: f64, max: f64) -> Result<u16> {
    Ok((100. * stored_double(s, min, max)?).round() as u16)
}

fn normalize(incoming: Settings, before: Records) -> Result<UwpSettingsPreview> {
    let mut after = Settings::new();
    let mut added = 0;
    let mut player = match before.get(PREFERENCES).and_then(Option::as_deref) {
        Some(raw) => {
            ensure!(raw.len() <= PREFERENCE_BYTES, "本地设置过大");
            serde_json::from_str::<Value>(raw)
                .ok()
                .filter(Value::is_object)
                .context("本地播放设置损坏")?
        }
        None => json!({}),
    };
    ensure!(
        player.get("danmaku").is_none_or(Value::is_object),
        "本地弹幕设置损坏"
    );
    let original = player.clone();
    let count = incoming.len();
    for (key, raw) in incoming {
        let s = raw.trim();
        let index = |choices: &[&str]| -> Result<String> {
            Ok(choices[integer(s, 0, (choices.len() - 1) as u16)? as usize].to_owned())
        };
        let flag = || -> Result<String> { Ok(u8::from(boolean(s)?).to_string()) };
        let app = match key {
            "theme" => Some(("theme", index(&["system", "light", "dark"])?)),
            "PaneDisplayMode" => Some(("navigation", index(&["left", "top"])?)),
            "newWindowLiveRoom" => Some(("new_window", flag()?)),
            "MouseBack" => Some(("mouse_back", flag()?)),
            "XboxMode" => Some(("gamepad", index(&["1", "0"])?)),
            _ => None,
        };
        if let Some((name, value)) = app {
            after.insert(name, value);
            continue;
        }
        match key {
            "VideoDecoder" => player["decoder"] = json!(index(&["auto", "hardware", "software"])?),
            // UWP NumberBox 保存 double；当前客户端使用整数字号，先检查原值再取整。
            "MessageFontSize" => {
                player["font_size"] = json!(stored_double(s, 10., 64.)?.round() as u16)
            }
            "PlayerRightDetailWidth" => player["sidebar"] = json!(stored_double(s, 100., 16384.)?),
            "PlayerVolume" => player["volume"] = json!(percent(s, 0., 1.)?),
            // 旧键确为 PlayeBrightness，保存的是黑色遮罩的不透明度。
            "PlayeBrightness" => player["brightness"] = json!(100 - percent(s, 0., 1.)?),
            "LiveCleanCount" => player["limit"] = json!(integer(s, 40, 1000)?),
            "KeepSuperChat" => player["keep_super_chat"] = json!(boolean(s)?),
            "LiveDanmuShieldWordString1" => {
                let words = simple_live_exchange::decode_keywords(s.as_bytes())
                    .context(INVALID)?
                    .words;
                let mut merged = read_keywords(&player);
                if let Some(local) = player.get("keywords") {
                    ensure!(local == &json!(merged), "本地词表需要修复");
                } else if let Some(legacy) = player.get("keyword").filter(|v| !v.is_null()) {
                    ensure!(
                        legacy == "" || merged.first().is_some_and(|v| legacy == v),
                        "本地词表需要修复"
                    );
                }
                for word in words {
                    if !merged.contains(&word) {
                        ensure!(merged.len() < MAX_KEYWORDS, "合并后屏蔽词超过上限");
                        merged.push(word);
                        added += 1;
                    }
                }
                if added > 0 {
                    set_words(&mut player, &merged);
                }
            }
            "LiveDanmuShowBool" => {
                let enabled = boolean(s)?;
                player["danmaku"]["enabled"] = json!(enabled);
                if before.get("danmaku").is_some_and(Option::is_some) {
                    after.insert("danmaku", u8::from(enabled).to_string());
                }
            }
            "LiveTopMargin" => player["danmaku"]["top"] = json!(integer(s, 0, 100)?),
            "LiveDanmuArea" => player["danmaku"]["area"] = json!(percent(s, 0.1, 1.)?),
            "LiveDanmuFontZoom" => player["danmaku"]["scale"] = json!(percent(s, 0.1, 2.)?),
            "LiveDanmuSpeed" => player["danmaku"]["duration"] = json!(integer(s, 1, 25)?),
            "LiveDanmuOpacity" => player["danmaku"]["opacity"] = json!(percent(s, 0.1, 1.)?),
            "LiveDanmuBold" => player["danmaku"]["bold"] = json!(boolean(s)?),
            "LiveDanmuColourful" => player["danmaku"]["colored"] = json!(boolean(s)?),
            "LiveDanmuStyle" => {
                player["danmaku"]["effect"] = json!(index(&["projection", "none", "outline"])?)
            }
            _ => anyhow::bail!(INVALID),
        }
    }
    if player != original {
        let encoded = serde_json::to_string(&player)?;
        ensure!(encoded.len() <= PREFERENCE_BYTES, "合并后播放设置过大");
        after.insert(PREFERENCES, encoded);
    }
    after.retain(|key, value| before.get(key).and_then(Option::as_ref) != Some(value));
    Ok(UwpSettingsPreview {
        before,
        after,
        count,
        added,
    })
}

impl Store {
    fn migration_records(&self) -> Result<Records> {
        [
            "theme",
            "navigation",
            "new_window",
            "mouse_back",
            "gamepad",
            "danmaku",
            PREFERENCES,
        ]
        .into_iter()
        .map(|k| Ok((k, self.setting(k)?)))
        .collect()
    }

    pub fn preview_uwp_settings(&self, snapshot: UwpSettings) -> Result<UwpSettingsPreview> {
        let tx = self.db.unchecked_transaction()?;
        let before = self.migration_records()?;
        tx.commit()?;
        normalize(snapshot.0, before)
    }

    /// 只更新白名单中的非凭据项。与设置页和播放窗共用一份播放偏好。
    pub fn apply_uwp_settings(&self, plan: UwpSettingsPreview) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        ensure!(
            self.migration_records()? == plan.before,
            "本地设置已更改，请重新预览"
        );
        for (name, value) in plan.after {
            self.set_setting(name, &value)?;
        }
        tx.commit()?;
        Ok(())
    }
}
