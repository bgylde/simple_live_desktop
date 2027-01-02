//! 置顶卡片的展示时间和平台金额。斗鱼只给停留时间或截止时间，虎牙给倒计时。

#[derive(Clone, PartialEq, Eq)]
pub struct Card {
    /// 平台原始 ID，只在当前站点、房间和会话内比较，不能转成浮点数。
    pub id: Option<String>,
    pub user: String,
    pub text: String,
    pub placeholder: bool,
    pub amount: Amount,
    /// 斗鱼为接收时刻，虎牙为倒计时推算的展示起点，均非服务端发送时间。
    pub display_from: u64,
    /// 没有可靠期限时仅显示在历史列表。
    pub end_time: Option<u64>,
    pub color: u32,
    pub bottom_color: u32,
}

impl Card {
    /// 播放器定时刷新时也应检查截止时间，静默房间不能依赖下一帧弹幕触发过期。
    pub fn active(&self, now: u64) -> bool {
        self.end_time.is_some_and(|end| end > now)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Amount {
    DouyuCents(Option<u64>),
    HuyaHundredths(Option<u64>),
}

impl Amount {
    /// 缺少金额时不推断支付性质或货币。
    pub fn price_label(self) -> Option<String> {
        match self {
            Self::DouyuCents(None) | Self::HuyaHundredths(None) => None,
            _ => Some(self.label()),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::DouyuCents(None) => "高能留言".into(),
            Self::DouyuCents(Some(0)) => "免费".into(),
            Self::DouyuCents(Some(value)) => format!("¥{}", decimal(value)),
            Self::HuyaHundredths(None) => "上头条".into(),
            Self::HuyaHundredths(Some(value)) => format!("{}虎牙币", decimal(value)),
        }
    }
}

fn decimal(value: u64) -> String {
    let whole = value / 100;
    match value % 100 {
        0 => whole.to_string(),
        fraction if fraction % 10 == 0 => format!("{whole}.{}", fraction / 10),
        fraction => format!("{whole}.{fraction:02}"),
    }
}
