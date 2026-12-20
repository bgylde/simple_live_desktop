//! 旧版公开房间只有按清晰度分组的直链。只在没有 SDK 流配置时使用。
use super::{
    Quality, SiteError, SiteResult, Source, VideoCodec, array, check_access, declared_codec,
    number, record_failure, source, text,
};
use serde_json::Value;

pub(super) const LEVELS: [(&str, &str, &str); 5] = [
    ("origin", "ORIGIN", "原画"),
    ("uhd", "FULL_HD1", "蓝光"),
    ("hd", "HD1", "超清"),
    ("sd", "SD2", "高清"),
    ("ld", "SD1", "标清"),
];

pub(super) fn tracks(info: &Value) -> SiteResult<Vec<(Quality, Vec<Source>)>> {
    let root = [&info["room"]["stream_url"], &info["web_stream_url"]]
        .into_iter()
        .find(|s| s["flv_pull_url"].is_object() || s["hls_pull_url_map"].is_object())
        .ok_or(SiteError::Forbidden)?;
    let flv = &root["flv_pull_url"];
    let hls = &root["hls_pull_url_map"];
    check_access(flv)?;
    check_access(hls)?;
    let codec = declared_codec(root)?;
    let options = &root["live_core_sdk_data"]["pull_data"]["options"];
    let definitions = options.get("qualities").map(array).transpose()?;
    let mut reason = SiteError::Unsupported;
    let mut found = Vec::new();
    for (id, key, name) in LEVELS {
        let mut label = name.to_string();
        let mut video_codec = codec.unwrap_or(VideoCodec::Unknown);
        if let Some(definitions) = definitions {
            let Some(entry) = definitions.iter().take(32).find(|q| q["sdk_key"] == id) else {
                continue;
            };
            if entry["disable"] == true || number(&entry["disable"]).is_some_and(|n| n != 0) {
                continue;
            }
            match declared_codec(entry) {
                Err(err) => {
                    record_failure(&mut reason, err);
                    continue;
                }
                Ok(Some(c)) if codec.is_some_and(|v| c != v) => continue,
                Ok(Some(c)) => video_codec = c,
                _ => (),
            }
            let title = text(&entry["name"], 32);
            if !title.is_empty() {
                label = title;
            }
        }
        let mut lines = Vec::new();
        for (map, is_hls) in [(flv, false), (hls, true)] {
            if let Some(url) = map[key].as_str().filter(|s| !s.is_empty()) {
                match source(url, id, lines.len() + 1, video_codec) {
                    Ok(s) if s.stream.is_hls() == is_hls => lines.push(s),
                    Ok(_) => (),
                    Err(err) => record_failure(&mut reason, err),
                }
            }
        }
        if !lines.is_empty() {
            found.push((
                Quality {
                    id: id.into(),
                    label,
                },
                lines,
            ));
        }
    }
    found.sort_by_key(|(_, lines)| lines[0].stream.is_hls());
    if found.is_empty() {
        Err(reason)
    } else {
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{resolve_streams, tracks};
    use crate::SiteError;
    use serde_json::{Value, json};

    fn room() -> Value {
        json!({"room":{"status":2,"stream_url":{
            "flv_pull_url":{"HD1":"http://test.douyincdn.com/live/x.flv","SD2":"https://wrong.invalid/y.flv"},
            "hls_pull_url_map":{"ORIGIN":"https://test.douyinliving.com/live/x.m3u8","HD1":"https://test.douyincdn.com/hd.m3u8"}
        }}})
    }

    #[test]
    fn direct_map_groups_real_urls_and_prefers_flv() {
        let mut info = room();
        resolve_streams("", &mut info).unwrap();
        let tracks = tracks(&info).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].0.id, "hd");
        assert_eq!(tracks[0].1.len(), 2);
        assert!(!tracks[0].1[0].stream.is_hls());
        assert!(tracks[0].1[1].stream.is_hls());
        assert_eq!(tracks[1].0.id, "origin");
        assert!(
            tracks
                .iter()
                .flat_map(|(_, lines)| lines)
                .all(|s| s.video_codec == crate::VideoCodec::Unknown)
        );
    }

    #[test]
    fn direct_codec_is_declared_per_level_without_leaking_to_other_levels() {
        let mut info = room();
        let root = &mut info["room"]["stream_url"];
        root["live_core_sdk_data"] = json!({"pull_data":{"options":{"qualities":[
            {"sdk_key":"hd","VCodec":"H265"},{"sdk_key":"origin"}
        ]}}});
        let result = tracks(&info).unwrap();
        assert!(
            result[0]
                .1
                .iter()
                .all(|s| s.video_codec == crate::VideoCodec::Hevc)
        );
        assert_eq!(result[1].1[0].video_codec, crate::VideoCodec::Unknown);
        info["room"]["stream_url"]["VCodec"] = json!("AVC1");
        let result = tracks(&info).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0.id, "origin");
        assert_eq!(result[0].1[0].video_codec, crate::VideoCodec::Avc);
    }

    #[test]
    fn direct_map_respects_quality_limits_expiry_and_sdk_precedence() {
        let mut info = room();
        info["room"]["stream_url"]["live_core_sdk_data"] = json!({"pull_data":{"options":{"qualities":[
            {"sdk_key":"hd","disable":true},{"sdk_key":"origin","enableEncryption":true}
        ]}}});
        assert_eq!(tracks(&info).err(), Some(SiteError::Forbidden));
        info["room"]["stream_url"]["live_core_sdk_data"]["pull_data"] =
            json!({"stream_data":"$aa"});
        assert_eq!(resolve_streams("", &mut info), Err(SiteError::Malformed));
        assert_eq!(tracks(&info).err(), Some(SiteError::Forbidden));
        info["room"]["stream_url"] =
            json!({"flv_pull_url":{"HD1":"https://test.douyincdn.com/live/x.flv?expire=1"}});
        assert_eq!(tracks(&info).err(), Some(SiteError::Expired));
        info["room"]["stream_url"]["VCodec"] = json!("unknown");
        assert_eq!(tracks(&info).err(), Some(SiteError::Unsupported));
    }
}
