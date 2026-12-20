//! 只在显式指定站点时，抽测一个公开推荐房间的首条线路。禁止输出房间和媒体信息。
use simple_live_ffi::SiteRequest;
use simple_live_flv::{Demuxer, Event, Track};
use std::time::{Duration, Instant};

#[test]
#[ignore = "需联网并将 SIMPLE_LIVE_GUEST_FLV_PROBE 设为单个站点名，抽测公开访客 FLV 起播"]
fn public_guest_flv_start() -> Result<(), &'static str> {
    let site = std::env::var("SIMPLE_LIVE_GUEST_FLV_PROBE").unwrap_or_default();
    if !matches!(site.as_str(), "huya" | "douyu" | "bilibili" | "douyin") {
        return Err("未指定有效站点");
    }
    let room = SiteRequest::new()
        .recommend(&site, 1)
        .map_err(|_| "推荐不可用")?
        .rooms
        .into_iter()
        .find(|room| room.site == site && room.live)
        .ok_or("无公开直播间")?;
    let ticket = SiteRequest::new()
        .open_room(&site, &room.id)
        .map_err(|_| "未取得公开播放线路")?
        .ticket
        .ok_or("无访客播放票据")?;
    let reader = ticket.reader(0).map_err(|_| "无可用线路")?;
    if reader.open().map_err(|_| "线路打开失败")? != "flv" {
        return Err("首条线路并非 FLV");
    }

    // 只保留计数和解封装器的固定错误枚举。达到任一上限就停止，不尝试其他线路。
    let mut demuxer = Demuxer::new();
    let (mut audio, mut video, mut keys) = (0, 0, 0);
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut remaining = 4 * 1024 * 1024;
    while remaining > 0 && Instant::now() < deadline {
        let bytes = reader
            .read(remaining.min(64 * 1024))
            .map_err(|_| "读取失败")?;
        if bytes.is_empty() {
            break;
        }
        remaining -= bytes.len() as i32;
        let mut input = bytes.as_slice();
        while let Some(event) = demuxer.next(&mut input).map_err(|error| {
            eprintln!("demux={error:?} audio={audio} video={video} keyframes={keys}");
            "解封装失败"
        })? {
            if let Event::Sample(sample) = event {
                match sample.track {
                    Track::Audio => audio += 1,
                    Track::Video => {
                        video += 1;
                        keys += u32::from(sample.keyframe);
                    }
                }
                if video >= 30 && keys > 0 {
                    eprintln!("audio={audio} video={video} keyframes={keys}");
                    return Ok(());
                }
            }
        }
    }
    Err("达到读取限制或流已结束，未取得足够的可解码视频样本")
}
