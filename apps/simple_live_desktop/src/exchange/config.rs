//! Simple Live v1 配置。Flutter 的 settingsBox 可能含登录信息，只读写明确支持的字段。
//! 桌面端特有设置单列在顶层 desktop 中，Flutter 导入时不会把它们存入 settingsBox。
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use simple_live_store::{
    MAX_KEYWORDS, PREFERENCE_BYTES, PREFERENCES, Store, read_keywords, valid_keyword,
};
use std::{
    env::consts::OS,
    fs::{self, File},
    io::Read,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[cfg(test)]
mod tests;

const LIMIT: u64 = 256 * 1024;
const INVALID: &str = "配置项无效或超出范围";
const THEMES: [&str; 3] = ["system", "light", "dark"];

// 每行第一个选项为未持久化时的缺省值。macOS 不应用 Windows 专属外观和手柄设置。
const OPTIONS: &[(&str, &[&str])] = &[
    ("navigation", &["left", "top"]),
    ("new_window", &["0", "1"]),
    ("mouse_back", &["1", "0"]),
    ("auto_update_check", &["1", "0"]),
    ("muted", &["0", "1"]),
    #[cfg(windows)]
    ("material", &["mica", "alt", "solid"]),
    #[cfg(windows)]
    ("gamepad", &["0", "1"]),
];

// Rust 使用整数百分比，Flutter 读取 double。普通弹幕以 25 DIP 为 100%。
// 依次为桌面字段、Flutter 字段、各端范围、每 Flutter 单位对应的桌面单位数。
struct Scale(
    &'static str,
    &'static str,
    RangeInclusive<u16>,
    RangeInclusive<f64>,
    f64,
);
const SCALES: [Scale; 7] = [
    Scale("volume", "PlayerVolume", 0..=100, 0.0..=100.0, 1.0),
    Scale("font_size", "ChatTextSize", 10..=64, 8.0..=36.0, 1.0),
    Scale("scale", "DanmuSize", 10..=200, 8.0..=48.0, 4.0),
    Scale("duration", "DanmuSpeed", 1..=25, 4.0..=20.0, 1.0),
    Scale("area", "DanmuArea", 10..=100, 0.1..=1.0, 100.0),
    Scale("opacity", "DanmuOpacity", 10..=100, 0.1..=1.0, 100.0),
    Scale("top", "DanmuTopMargin", 0..=100, 0.0..=48.0, 1.0),
];

fn player_field<'a>(player: &'a mut Value, key: &str) -> &'a mut Value {
    match key {
        "top" | "scale" | "duration" | "area" | "opacity" | "colored" | "effect" => {
            &mut player["danmaku"][key]
        }
        _ => &mut player[key],
    }
}

// 导入和导出共用同一列白名单。任何原始播放器对象都不能直接写到文件。
fn desktop_player_fields(source: &Value, target: &mut Value) -> Result<()> {
    for key in [
        "limit",
        "keep_super_chat",
        "brightness",
        "sidebar",
        "colored",
        "effect",
    ] {
        let raw = match key {
            "colored" | "effect" => &source["danmaku"][key],
            _ => &source[key],
        };
        if raw.is_null() {
            continue;
        }
        let valid = match key {
            "limit" => raw.as_u64().is_some_and(|n| (40..=1000).contains(&n)),
            "brightness" => raw.as_u64().is_some_and(|n| n <= 100),
            "sidebar" => raw.as_f64().is_some_and(|n| (100.0..=16384.0).contains(&n)),
            "effect" => matches!(
                raw.as_str(),
                Some("outline" | "shadow" | "projection" | "none")
            ),
            _ => raw.is_boolean(),
        };
        ensure!(valid, INVALID);
        *player_field(target, key) = raw.clone();
    }
    Ok(())
}

fn local_player(store: &Store) -> Result<(Option<String>, Value)> {
    let old = store.setting(PREFERENCES)?;
    let raw = old.as_deref().unwrap_or("{}");
    ensure!(raw.len() <= PREFERENCE_BYTES, "本地播放设置过大");
    let player: Value = serde_json::from_str(raw).context("本地播放设置损坏")?;
    ensure!(
        player.is_object() && player.get("danmaku").is_none_or(Value::is_object),
        "本地播放设置损坏"
    );
    // 沿用单独导出屏蔽词时的校验，避免在备份时静默截断无效的本地列表。
    store.export_list(simple_live_store::List::Keywords)?;
    Ok((old, player))
}

fn backup(store: &Store) -> Result<Value> {
    let (_, mut player) = local_player(store)?;
    let defaults = store.player_defaults()?;
    let theme = store.setting("theme")?.unwrap_or_else(|| "system".into());
    let mut config = json!({
        "ThemeMode": THEMES.iter().position(|&s| s == theme).unwrap_or(0),
        "HardwareDecode": defaults.decoder != "software",
        "DanmuEnable": defaults.danmaku,
    });
    let mut desktop = json!({});
    if theme == "contrast" {
        desktop["theme"] = json!("contrast");
    }
    if defaults.decoder == "hardware" {
        desktop["decoder"] = json!("hardware");
    }
    for &(key, choices) in OPTIONS {
        let value = store.setting(key)?;
        let value = value.as_deref().unwrap_or(choices[0]);
        ensure!(choices.contains(&value), INVALID);
        desktop[key] = json!(value);
    }
    player["font_size"] = json!(defaults.font_size);
    player["limit"] = json!(defaults.limit);
    player["keep_super_chat"] = json!(defaults.keep_super_chat);
    desktop_player_fields(&player, &mut desktop)?;
    if let Some(bold) = player["danmaku"]["bold"].as_bool() {
        config["DanmuFontWeight"] = json!(if bold { 7 } else { 4 });
    }
    for Scale(key, name, rust, dart, units) in SCALES {
        let raw = player_field(&mut player, key);
        if raw.is_null() {
            continue;
        }
        let n = raw
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| rust.contains(n))
            .context(INVALID)?;
        let original = f64::from(n) / units;
        let mapped = original.clamp(*dart.start(), *dart.end());
        config[name] = json!(mapped);
        if mapped != original {
            desktop[key] = json!(n);
        }
    }
    let shield: Map<_, _> = defaults
        .keywords
        .iter()
        .map(|word| (word.clone(), json!(word)))
        .collect();
    // JSON 对象不保证顺序。保留屏蔽词在桌面端的编辑顺序。
    desktop["keywords"] = json!(defaults.keywords);
    Ok(json!({
        "type": "simple_live", "version": 1, "platform": OS,
        "time": SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_millis(),
        "config": config, "shield": shield, "desktop": desktop
    }))
}

pub(super) fn export(store: &Store, path: &Path) -> Result<()> {
    let data = backup(store)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(temp.as_file_mut(), &data)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

fn read(path: &Path) -> Result<Value> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && (2..=LIMIT).contains(&meta.len()),
        "请选择不超过 256 KiB 的配置文件"
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == meta.len(), "配置文件已变化");
    let data: Value =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))?;
    ensure!(
        data["type"] == "simple_live"
            && data["version"] == 1
            && data["config"].is_object()
            && data["shield"].is_object()
            && data.get("desktop").is_none_or(Value::is_object)
            && data.get("time").is_none_or(Value::is_u64)
            && matches!(
                data["platform"].as_str(),
                Some("windows" | "macos" | "linux" | "android" | "ios" | "fuchsia")
            ),
        "请使用 Simple Live v1 配置文件"
    );
    Ok(data)
}

fn keywords(data: &Value) -> Result<Vec<String>> {
    let shield = data["shield"].as_object().context(INVALID)?;
    ensure!(shield.len() <= MAX_KEYWORDS, "屏蔽词超过上限");
    let mut words = Vec::new();
    for entry in shield.values() {
        let word = entry
            .as_str()
            .filter(|word| valid_keyword(word))
            .context("无效的屏蔽词")?
            .trim()
            .to_owned();
        ensure!(!words.contains(&word), "屏蔽词重复");
        words.push(word);
    }
    if let Some(order) = data["desktop"].get("keywords") {
        let ordered: Vec<String> =
            serde_json::from_value(order.clone()).map_err(|_| anyhow::anyhow!(INVALID))?;
        ensure!(
            ordered.len() == words.len() && words.iter().all(|s| ordered.contains(s)),
            "屏蔽词与排序不一致"
        );
        words = ordered;
    }
    Ok(words)
}

#[derive(PartialEq, Eq)]
pub(super) struct Preview {
    path: PathBuf,
    platform: String,
    changes: Vec<(&'static str, Option<String>, String)>,
    fields: usize,
    old_words: usize,
    new_words: usize,
    removed: usize,
}

impl Preview {
    pub(super) fn summary(&self) -> String {
        let source = if self.platform == OS {
            String::new()
        } else {
            format!("配置来自 {}，与本机平台不同。", self.platform)
        };
        if self.changes.is_empty() {
            return format!("{source}支持的设置和屏蔽词与本机一致。");
        }
        format!(
            "{source}将更新 {} 项界面和播放设置，不导入账号和连接信息。屏蔽词将从 {} 个替换为 {} 个，移除 {} 个。",
            self.fields, self.old_words, self.new_words, self.removed
        )
    }

    fn change(&mut self, key: &'static str, old: Option<String>, value: String) {
        if old.as_ref() != Some(&value) {
            self.changes.push((key, old, value));
        }
    }
}

fn changed_fields(before: &Value, after: &Value) -> usize {
    let Some(fields) = after.as_object() else {
        return 0;
    };
    fields
        .iter()
        .filter(|(key, value)| key.as_str() != "danmaku" && before[key.as_str()] != **value)
        .count()
}

pub(super) fn preview(store: &Store, path: &Path) -> Result<Preview> {
    let data = read(path)?;
    let config = &data["config"];
    let desktop = &data["desktop"];
    let (old, mut player) = local_player(store)?;
    let local = read_keywords(&player);
    let words = keywords(&data)?;
    let mut plan = Preview {
        path: path.into(),
        platform: data["platform"].as_str().context(INVALID)?.to_owned(),
        changes: vec![],
        fields: 0,
        old_words: local.len(),
        new_words: words.len(),
        removed: local.iter().filter(|w| !words.contains(w)).count(),
    };
    if let Some(mode) = config.get("ThemeMode") {
        let index = mode.as_u64().filter(|i| *i < 3).context(INVALID)?;
        let theme = if desktop["theme"] == "contrast" {
            "contrast"
        } else {
            THEMES[index as usize]
        };
        plan.change("theme", store.setting("theme")?, theme.into());
    }
    for &(key, choices) in OPTIONS {
        if let Some(value) = desktop.get(key) {
            let value = value
                .as_str()
                .filter(|s| choices.contains(s))
                .context(INVALID)?;
            plan.change(key, store.setting(key)?, value.into());
        }
    }
    plan.fields = plan.changes.len();
    let original = player.clone();
    if let Some(enabled) = config.get("HardwareDecode") {
        player["decoder"] = if !enabled.as_bool().context(INVALID)? {
            json!("software")
        } else if desktop["decoder"] == "hardware" {
            json!("hardware")
        } else {
            json!("auto")
        };
    }
    if let Some(enabled) = config.get("DanmuEnable") {
        player["danmaku"]["enabled"] = json!(enabled.as_bool().context(INVALID)?);
        if let Some(legacy) = store.setting("danmaku")? {
            if legacy == "0" && original["danmaku"]["enabled"] == true && enabled == true {
                plan.fields += 1;
            }
            plan.change("danmaku", Some(legacy), "1".into());
        }
    }
    if let Some(weight) = config.get("DanmuFontWeight") {
        let weight = weight
            .as_u64()
            .filter(|n| (1..=9).contains(n))
            .context(INVALID)?;
        player["danmaku"]["bold"] = json!(weight >= 6);
    }
    for Scale(key, name, rust, dart, units) in SCALES {
        let Some(value) = config.get(name) else {
            continue;
        };
        let n = value.as_f64().context(INVALID)?;
        ensure!(dart.contains(&n), INVALID);
        let number = if let Some(precise) = desktop.get(key) {
            precise
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .filter(|n| rust.contains(n))
                .context(INVALID)?
        } else {
            ((n * units).round() as u16).clamp(*rust.start(), *rust.end())
        };
        *player_field(&mut player, key) = json!(number);
    }
    desktop_player_fields(desktop, &mut player)?;
    plan.fields += changed_fields(&original, &player)
        + changed_fields(&original["danmaku"], &player["danmaku"]);
    if words != local {
        player["keywords"] = json!(words);
        player["keyword"] = json!(words.first());
    }
    if original != player {
        let encoded = serde_json::to_string(&player)?;
        ensure!(encoded.len() <= PREFERENCE_BYTES, "合并后播放设置过大");
        plan.change(PREFERENCES, old, encoded);
    }
    Ok(plan)
}

pub(super) fn apply(store: &Store, plan: Preview) -> Result<()> {
    // 只保留实际要写入的字段。预览时的 Flutter 原始配置可能包括凭据。
    ensure!(
        preview(store, &plan.path)? == plan,
        "配置文件或本地设置已变化，请重新预览"
    );
    let changes: Vec<_> = plan
        .changes
        .iter()
        .map(|(key, old, value)| (*key, old.as_deref(), value.as_str()))
        .collect();
    store.compare_and_set_settings(&changes)
}
