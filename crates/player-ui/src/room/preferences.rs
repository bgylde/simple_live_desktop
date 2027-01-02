//! 客户端播放偏好。后台只传值对象，UI 线程只读取与恢复窗口状态。
use super::Room;
use crate::{cli::Options, decoder::mode_name};
use gpui::{App, Context};
use player_core::DecoderMode;
use serde_json::{Value, json};
#[cfg(test)]
use simple_live_danmaku::MAX_KEYWORDS;
use simple_live_danmaku::{Effect, MAX_CHAT, Settings};
use simple_live_store::{PlayerDefaults, PlayerSave, Store};

use simple_live_store::PREFERENCES as KEY;

/// 缺少或损坏的字段沿用播放器初始值。只持久化已应用的屏蔽词，不记录输入草稿。
#[derive(Default)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) struct Preferences {
    volume: Option<u8>,
    shade: super::slide::Shade,
    decoder: Option<DecoderMode>,
    sidebar: Option<f32>,
    settings: Settings,
    hide_overlay: bool,
    font_size: Option<u16>,
    limit: Option<usize>,
    keywords: Vec<String>,
    expire_paid: bool,
}

impl Preferences {
    pub(crate) fn load(db: &Store) -> Self {
        let mut prefs = db
            .setting(KEY)
            .ok()
            .flatten()
            .and_then(|value| Self::parse(&value))
            .unwrap_or_default();
        // 旧版桌面端单独存放全局弹幕开关。设置页首次手动切换时将其并入播放偏好。
        if db.setting("danmaku").ok().flatten().as_deref() == Some("0") {
            prefs.hide_overlay = true;
        }
        prefs
    }

    fn parse(value: &str) -> Option<Self> {
        if value.len() > simple_live_store::PREFERENCE_BYTES {
            return None;
        }
        let row: Value = serde_json::from_str(value).ok()?;
        row.as_object()?;
        let d = &row["danmaku"];
        let defaults = Settings::default();
        let number = |name: &str, low: u16, high: u16, fallback: u16| {
            d[name]
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .filter(|v| (low..=high).contains(v))
                .unwrap_or(fallback)
        };
        // 旧版保存相对速度百分数和是否描边。旧的 false 对应 1 DIP 偏移投影。
        let legacy_duration = (1000. / f32::from(number("speed", 50, 300, 100))).round() as u16;
        let effect = match d.get("effect") {
            Some(value) => Effect::ALL
                .into_iter()
                .find(|e| Some(e.key()) == value.as_str())
                .unwrap_or_default(),
            None if d["outline"].as_bool() == Some(false) => Effect::Projection,
            _ => Effect::default(),
        };
        let settings = Settings {
            top: number("top", 0, 200, defaults.top).min(100),
            area: number("area", 10, 100, defaults.area),
            scale: number("scale", 10, 200, defaults.scale),
            duration: number("duration", 1, 25, legacy_duration),
            opacity: number("opacity", 10, 100, defaults.opacity),
            effect,
            bold: d["bold"].as_bool().unwrap_or(defaults.bold),
            block_emotes: d["block_emotes"].as_bool().unwrap_or(false),
            colored: d["colored"].as_bool().unwrap_or(defaults.colored),
        };
        let keywords = simple_live_store::read_keywords(&row);
        Some(Self {
            shade: row["brightness"]
                .as_u64()
                .filter(|v| *v <= 100)
                .map(|v| super::slide::Shade::from_brightness(v as u8))
                .unwrap_or_default(),
            volume: row["volume"]
                .as_u64()
                .filter(|v| *v <= 100)
                .map(|v| v as u8),
            decoder: match row["decoder"].as_str().unwrap_or_default() {
                "auto" => Some(DecoderMode::Auto),
                "software" => Some(DecoderMode::Software),
                "hardware" => Some(DecoderMode::Hardware),
                _ => None,
            },
            sidebar: row["sidebar"]
                .as_f64()
                .filter(|v| (100.0..=16_384.0).contains(v))
                .map(|v| v as f32),
            settings,
            hide_overlay: d["enabled"].as_bool() == Some(false),
            font_size: row["font_size"]
                .as_u64()
                .filter(|v| (10..=64).contains(v))
                .map(|v| v as u16),
            limit: row["limit"]
                .as_u64()
                .filter(|v| (40..=MAX_CHAT as u64).contains(v))
                .map(|v| v as usize),
            keywords,
            expire_paid: row["keep_super_chat"].as_bool() == Some(false),
        })
    }

    fn initial_defaults(&self) -> PlayerDefaults {
        PlayerDefaults {
            decoder: mode_name(self.decoder.unwrap_or_default()),
            font_size: self.font_size.unwrap_or(14),
            limit: self.limit.unwrap_or(200) as u16,
            keep_super_chat: !self.expire_paid,
            keywords: self.keywords.clone(),
            danmaku: !self.hide_overlay,
        }
    }

    pub(crate) fn apply_options(&self, opts: &mut Options) {
        opts.volume = opts.volume.or(self.volume);
        if opts.decoder == DecoderMode::Auto {
            opts.decoder = self.decoder.unwrap_or_default();
        }
    }

    /// 创建互动引擎后、首批消息到达前调用。
    pub(super) fn attach(self, room: &mut Room, cx: &mut Context<Room>) {
        room.sidebar = self.sidebar.unwrap_or(room.sidebar);
        room.shade = self.shade;
        room.settings = self.settings;
        room.enabled = room
            .comments
            .restore_enabled(room.enabled, !self.hide_overlay);
        let keyword = room.panel.update(cx, |panel, cx| {
            panel.paid.expire = self.expire_paid;
            let keyword = panel.restore_interaction(self.font_size, self.limit, self.keywords);
            cx.notify();
            keyword
        });
        room.sync_chat_limit(cx);
        room.comments.block(&keyword);
    }

    pub(super) fn snapshot(room: &Room, cx: &App) -> Self {
        let (font_size, limit, keyword) = room.panel.read(cx).saved_interaction();
        Self {
            shade: room.shade,
            volume: Some((room.session.volume().clamp(0., 1.) * 100.).round() as u8),
            // 自动模式回退到软解时，下一次仍按用户选择尝试硬解。
            decoder: room.live.as_ref().map(|live| live.requested()),
            sidebar: Some(room.sidebar),
            settings: room.settings.normalized(),
            hide_overlay: !room.comments.saved_enabled(room.enabled),
            font_size: Some(font_size),
            limit: Some(limit),
            keywords: keyword.to_owned(),
            expire_paid: room.panel.read(cx).paid.expire,
        }
    }

    fn value(&self) -> Value {
        let settings = self.settings;
        json!({
            "brightness": self.shade.brightness(),
            "volume": self.volume, "decoder": self.decoder.map(mode_name),
            "sidebar": self.sidebar, "font_size": self.font_size, "limit": self.limit,
            "keywords": self.keywords, "keyword": self.keywords.first(), "keep_super_chat": !self.expire_paid,
            "danmaku": {
                "top": settings.top, "area": settings.area, "scale": settings.scale,
                "duration": settings.duration, "opacity": settings.opacity,
                "enabled": !self.hide_overlay, "effect": settings.effect.key(),
                "bold": settings.bold, "colored": settings.colored, "block_emotes": settings.block_emotes,
            }
        })
    }

    pub(crate) fn save(&self, db: &Store, opened: &Self) -> anyhow::Result<PlayerSave> {
        db.save_player_snapshot(self.value(), &opened.initial_defaults(), &opened.value())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};

    #[test]
    fn reopen_keeps_applied_values_and_other_client_settings() -> anyhow::Result<()> {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("simple_live_prefs-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("temporary.db");
        let db = Store::open(&path)?;
        assert!(Preferences::load(&db) == Preferences::default());
        db.set_setting("muted", "1")?;
        db.set_setting("danmaku", "0")?;
        db.set_setting(KEY, "{")?;
        assert!(
            Preferences::load(&db)
                == Preferences {
                    hide_overlay: true,
                    ..Default::default()
                }
        );
        let saved = Preferences {
            volume: Some(0),
            shade: super::super::slide::Shade::from_brightness(34),
            decoder: Some(DecoderMode::Software),
            sidebar: Some(337.5),
            font_size: Some(18),
            limit: Some(1_000),
            keywords: vec!["屏蔽词🌕".into(), "第二个词".into()],
            expire_paid: true,
            hide_overlay: true,
            settings: Settings {
                top: 0,
                area: 30,
                scale: 145,
                duration: 8,
                opacity: 60,
                effect: Effect::Shadow,
                bold: false,
                colored: false,
                block_emotes: true,
            },
        };
        saved.save(&db, &Preferences::load(&db))?;
        drop(db);
        let db = Store::open(&path)?;
        assert!(Preferences::load(&db) == saved);
        assert_eq!(db.setting("muted")?.as_deref(), Some("1"));
        assert_eq!(db.setting("danmaku")?.as_deref(), Some("0"));
        drop(db);
        for effect in Effect::ALL {
            let mut changed = Preferences::load(&Store::open(&path)?);
            changed.settings.effect = effect;
            let db = Store::open(&path)?;
            changed.save(&db, &Preferences::load(&db))?;
            drop(db);
            let reopened = Preferences::load(&Store::open(&path)?);
            assert_eq!(reopened.settings.effect, effect);
            assert!(reopened.hide_overlay);
            assert_eq!(reopened.keywords, saved.keywords);
        }
        fs::remove_file(path)?;
        fs::remove_dir(dir)?;
        Ok(())
    }

    #[test]
    fn legacy_projection_speed_and_new_style_preferences() {
        let legacy =
            Preferences::parse(r#"{"danmaku":{"outline":false,"speed":200,"top":176}}"#).unwrap();
        assert_eq!(legacy.settings.effect, Effect::Projection);
        assert_eq!((legacy.settings.duration, legacy.settings.top), (5, 100));
        let regular = Preferences::parse(r#"{"danmaku":{"speed":50,"outline":true}}"#).unwrap();
        assert_eq!(regular.settings.effect, Effect::Outline);
        assert_eq!(regular.settings.duration, 20);
        let current = Preferences::parse(r#"{"font_size":64,"limit":40,"danmaku":{"effect":"none","outline":true,"duration":25,"speed":200,"scale":10}}"#).unwrap();
        assert_eq!((current.font_size, current.limit), (Some(64), Some(40)));
        assert_eq!(
            (
                current.settings.effect,
                current.settings.duration,
                current.settings.scale
            ),
            (Effect::None, 25, 10)
        );
        let bad = Preferences::parse(
            r#"{"font_size":65,"limit":1001,"danmaku":{"effect":"unknown","duration":0}}"#,
        )
        .unwrap();
        assert!(bad == Preferences::default());
    }

    #[test]
    fn damaged_fields_do_not_discard_other_choices() {
        let saved = Preferences::parse(
            r#"{
            "volume":101,"brightness":101,"decoder":"unknown","sidebar":-1,"font_size":500,"limit":0,
            "keyword":"a\nb", "danmaku":{"top":65536,"area":90,"scale":0,"speed":-1,
            "opacity":"0","outline":1,"bold":false,"colored":null}
        }"#,
        )
        .unwrap();
        let expected = Preferences {
            settings: Settings {
                area: 90,
                bold: false,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(saved == expected);
        assert!(Preferences::parse("[]").is_none());
        let oversized = format!("{{}}{}", " ".repeat(simple_live_store::PREFERENCE_BYTES));
        assert!(Preferences::parse(&oversized).is_none());
        let word = |n| {
            Preferences::parse(&json!({"keyword": "🌕".repeat(n)}).to_string())
                .unwrap()
                .keywords
                .into_iter()
                .next()
                .unwrap_or_default()
        };
        assert_eq!(word(32), "🌕".repeat(32));
        assert!(word(33).is_empty());
    }

    #[test]
    fn keyword_list_overrides_legacy_value_and_rejects_bad_entries() {
        let read = |s| Preferences::parse(s).unwrap().keywords;
        assert_eq!(read(r#"{"keyword":" 旧词 "}"#), ["旧词"]);
        assert!(read(r#"{"keyword":"旧词","keywords":[]}"#).is_empty());
        assert_eq!(
            read(r#"{"keywords":[" 甲",false,"乙","甲","", "a\nb"]}"#),
            ["甲", "乙"]
        );
        let words: Vec<_> = (0..MAX_KEYWORDS + 2)
            .map(|i| format!("{}{i:03}", "界".repeat(61)))
            .collect();
        assert_eq!(
            read(&json!({"keywords":words}).to_string()),
            &words[..MAX_KEYWORDS]
        );
    }

    #[test]
    fn player_options_keep_explicit_overrides_and_independent_switches() {
        let saved = Preferences::parse(r#"{"volume":65,"decoder":"hardware"}"#).unwrap();
        let mut opts = Options {
            muted: true,
            no_danmaku: true,
            ..Default::default()
        };
        saved.apply_options(&mut opts);
        assert_eq!(opts.volume, Some(65));
        assert_eq!(opts.decoder, DecoderMode::Hardware);
        assert!(opts.muted && opts.no_danmaku);
        opts.volume = Some(20);
        opts.decoder = DecoderMode::Software;
        saved.apply_options(&mut opts);
        assert_eq!(opts.volume, Some(20));
        assert_eq!(opts.decoder, DecoderMode::Software);
    }
}
