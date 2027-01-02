//! 读写现有播放设置。仅提交在房间实际修改过的字段，命令行覆盖值只在本次生效。
use super::*;
use serde_json::{Value, json};
use simple_live_danmaku::{Effect, Settings};
use simple_live_store::{PREFERENCE_BYTES, PREFERENCES, PlayerDefaults, Store};

pub(super) struct Preferences {
    pub basic: PlayerDefaults,
    pub style: Settings,
    pub brightness: u8,
    volume: Option<u8>,
}

impl Preferences {
    pub fn load(db: &Store) -> Result<Self> {
        let basic = db.player_defaults()?;
        let value = db
            .setting(PREFERENCES)?
            .filter(|s| s.len() <= PREFERENCE_BYTES)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null);
        Ok(Self::parse(basic, &value))
    }

    fn parse(basic: PlayerDefaults, value: &Value) -> Self {
        let percent = |key: &str| value[key].as_u64().filter(|n| *n <= 100).map(|n| n as u8);
        let d = &value["danmaku"];
        let read = |key: &str, range: std::ops::RangeInclusive<u16>, default| {
            d[key]
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .filter(|n| range.contains(n))
                .unwrap_or(default)
        };
        let duration = (1000. / f32::from(read("speed", 50..=300, 100))).round() as u16;
        let effect = match d.get("effect") {
            Some(v) => Effect::ALL
                .into_iter()
                .find(|e| v.as_str() == Some(e.key()))
                .unwrap_or_default(),
            None if d["outline"] == false => Effect::Projection,
            None => Effect::default(),
        };
        Self {
            basic,
            volume: percent("volume"),
            brightness: percent("brightness").unwrap_or(100),
            style: Settings {
                top: read("top", 0..=200, 0).min(100),
                area: read("area", 10..=100, 100),
                scale: read("scale", 10..=200, 100),
                duration: read("duration", 1..=25, duration),
                opacity: read("opacity", 10..=100, 100),
                effect,
                bold: d["bold"].as_bool().unwrap_or(false),
                block_emotes: d["block_emotes"].as_bool().unwrap_or(false),
                colored: d["colored"].as_bool().unwrap_or(true),
            },
        }
    }

    pub fn apply(&self, options: &mut Options) {
        options.volume = options.volume.or(self.volume);
        if options.decoder == DecoderMode::Auto {
            options.decoder = match self.basic.decoder {
                "hardware" => DecoderMode::Hardware,
                "software" => DecoderMode::Software,
                _ => DecoderMode::Auto,
            };
        }
    }
}

fn snapshot(volume: u8, brightness: u8, style: Settings) -> Value {
    json!({
        "volume": volume, "brightness": brightness,
        "danmaku": {
            "top": style.top, "area": style.area, "scale": style.scale,
            "duration": style.duration, "opacity": style.opacity,
            "effect": style.effect.key(), "bold": style.bold, "colored": style.colored, "block_emotes": style.block_emotes,
        },
    })
}

fn changes(mut current: Value, opened: &Value) -> Value {
    if let Some(fields) = current["danmaku"].as_object_mut() {
        fields.retain(|k, v| opened["danmaku"][k] != *v);
    }
    if let Some(fields) = current.as_object_mut() {
        fields.retain(|k, v| opened[k] != *v && v.as_object().is_none_or(|obj| !obj.is_empty()));
    }
    current
}

impl Player {
    pub(super) fn track_preferences(&self, prefs: Preferences, cx: &mut Context<Self>) {
        let opened = snapshot(self.volume, self.brightness, prefs.style);
        cx.on_release(move |player, _| {
            let Some(room) = &player.room else { return };
            let patch = changes(
                snapshot(player.volume, player.brightness, room.style),
                &opened,
            );
            let enabled = room.overlay;
            let font_size = room.chat.font_size();
            let initial = prefs.basic;
            let changed = initial.danmaku != enabled || initial.font_size != font_size;
            let write_style = patch.as_object().is_some_and(|fields| !fields.is_empty());
            if !changed && !write_style {
                return;
            }
            let store = room.station.store.clone();
            let result = player.playback.host.save_preferences(move || {
                let db = store.lock().map_err(|_| anyhow!("数据库不可用"))?;
                if write_style {
                    db.save_player_snapshot(patch, &initial, &opened)?;
                }
                if changed {
                    // 设置页共享开关和字号，保留并发修改检测及旧开关迁移。
                    let next = PlayerDefaults {
                        danmaku: enabled,
                        font_size,
                        ..initial.clone()
                    };
                    db.edit_player_defaults(&initial, &next)?;
                }
                Ok(())
            });
            if result.is_err() {
                eprintln!("无法保存本次播放设置");
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_fields_and_invalid_values_match_desktop_preferences() {
        let prefs = Preferences::parse(
            PlayerDefaults::default(),
            &json!({
                "volume": 0, "brightness": 120,
                "danmaku": {"speed": 200, "opacity": 5, "scale": 110, "outline": false}
            }),
        );
        assert_eq!(prefs.volume, Some(0));
        assert_eq!(prefs.brightness, 100);
        assert_eq!(prefs.style.duration, 5);
        assert_eq!(prefs.style.scale, 110);
        assert_eq!(prefs.style.opacity, 100);
        assert_eq!(prefs.style.effect, Effect::Projection);
    }

    #[test]
    fn launch_overrides_do_not_reset_saved_audio_or_decoder() {
        let prefs = Preferences::parse(
            PlayerDefaults {
                decoder: "software",
                ..Default::default()
            },
            &json!({"volume": 79}),
        );
        let mut opts = Options {
            muted: true,
            ..Default::default()
        };
        prefs.apply(&mut opts);
        assert!(opts.muted);
        assert_eq!(opts.volume, Some(79));
        assert_eq!(opts.decoder, DecoderMode::Software);
        opts.volume = Some(25);
        opts.decoder = DecoderMode::Hardware;
        prefs.apply(&mut opts);
        assert_eq!(opts.volume, Some(25));
        assert_eq!(opts.decoder, DecoderMode::Hardware);
    }

    #[test]
    fn unchanged_volume_and_other_settings_are_never_overwritten() {
        let style = Settings::default();
        let opened = snapshot(0, 55, style);
        assert_eq!(changes(opened.clone(), &opened), json!({}));
        let updated = snapshot(0, 72, Settings { area: 40, ..style });
        assert_eq!(
            changes(updated, &opened),
            json!({"brightness":72, "danmaku":{"area":40}})
        );
    }
}
