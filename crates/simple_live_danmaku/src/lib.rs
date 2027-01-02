//! 弹幕输入、限制、模拟回放和轨道布局。由宿主提供媒体时钟及排版后的 DIP 宽度。
#![forbid(unsafe_code)]

mod replay;
#[cfg(test)]
mod tests;
mod tracks;

pub use replay::sample_message;
use std::{collections::VecDeque, sync::Arc, time::Duration};
pub use tracks::{Draw, Viewport};

pub const MAX_CHAT: usize = 1_000;
pub const MAX_PENDING: usize = 500;
pub const MAX_BATCH: usize = 64;
pub const MAX_TEXT_BYTES: usize = 384;
pub use simple_live_exchange::{KEYWORD_UNITS, MAX_KEYWORDS};
const CHAT_BYTES: usize = 192 * 1024;
const QUEUE_BYTES: usize = 96 * 1024;
const LATE: Duration = Duration::from_secs(2);

/// UWP 的 Overlap 是偏移 1 DIP 的底字，菜单称为投影。阴影是独立的柔边模式。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    #[default]
    Outline,
    Shadow,
    Projection,
    None,
}

impl Effect {
    pub const ALL: [Self; 4] = [Self::Outline, Self::Shadow, Self::Projection, Self::None];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Outline => "outline",
            Self::Shadow => "shadow",
            Self::Projection => "projection",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub top: u16,
    pub area: u16,
    pub scale: u16,
    /// UWP DanmakuDuration，标准滚动消息穿过完整弹幕区所需的秒数。
    pub duration: u16,
    pub opacity: u16,
    pub effect: Effect,
    pub bold: bool,
    pub colored: bool,
    pub block_emotes: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            top: 0,
            area: 100,
            scale: 100,
            duration: 10,
            opacity: 100,
            effect: Effect::Outline,
            bold: false,
            colored: true,
            block_emotes: false,
        }
    }
}

impl Settings {
    pub fn normalized(self) -> Self {
        Self {
            top: self.top.min(100),
            area: self.area.clamp(10, 100),
            scale: self.scale.clamp(10, 200),
            duration: self.duration.clamp(1, 25),
            opacity: self.opacity.clamp(10, 100),
            ..self
        }
    }

    /// 小窗只覆盖显示参数，退出小窗后原偏好仍然有效。
    pub fn for_mini(mut self, mini: bool) -> Self {
        if mini {
            self.scale = 50;
            self.duration = 6;
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Scroll,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    /// 0xRRGGBB，不接受外部文本标记。
    pub rgb: u32,
    /// 相对速度百分数，固定消息使用相同的停留时长。
    pub speed: u16,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            rgb: 0xffffff,
            speed: 100,
        }
    }
}

/// 实时消息抵达时确定画面处理方式。三个分支都保留原色互动历史。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Hidden,
    White,
    Colored,
}

impl Screen {
    pub fn new(enabled: bool, colored: bool) -> Self {
        if !enabled {
            Self::Hidden
        } else if colored {
            Self::Colored
        } else {
            Self::White
        }
    }
}

/// 已解码的首帧，按进程内唯一 ID 复用。正文仍用于过滤、选择和复制。
#[derive(Clone)]
pub struct InlineImage {
    pub range: std::ops::Range<usize>,
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl PartialEq for InlineImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.range == other.range
    }
}
impl Eq for InlineImage {}
impl std::fmt::Debug for InlineImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InlineImage(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub images: Option<Arc<[InlineImage]>>,
    /// 实时互动保留昵称，模拟回放由展示层生成。
    pub user: Option<Arc<str>>,
    pub id: u64,
    pub generation: u64,
    pub at: Duration,
    pub text: Arc<str>,
    pub kind: Kind,
    pub style: Style,
    pub priority: u8,
}

impl Message {
    pub fn payload_bytes(&self) -> usize {
        self.text.len()
            + self.user.as_deref().map_or(0, str::len)
            + self.images.as_deref().map_or(0, std::mem::size_of_val)
    }

    fn valid(&self) -> bool {
        self.user
            .as_deref()
            .is_none_or(|s| s.len() <= 192 && !s.chars().any(char::is_control))
            && self.text.len() <= MAX_TEXT_BYTES
            && !self.text.trim().is_empty()
            && self.text.chars().count() <= 128
            && !self.text.chars().any(|c| {
                c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}')
            })
    }
}

/// 整个引擎生命周期累计。模拟回放在每代中按槽位 ID 各计一次关键词拦截和
/// 一次首次布局拒绝（无轨道或过宽），反复重排不重复计数。外部输入按提交条目计。
#[derive(Debug, Clone, Copy, Default)]
pub struct Counts {
    pub stale: u64,
    pub blocked: u64,
    pub invalid: u64,
    pub expired: u64,
    pub overflow: u64,
    pub no_track: u64,
    pub too_wide: u64,
    pub chat_evicted: u64,
}

impl Counts {
    pub fn limited(self) -> u64 {
        self.overflow + self.no_track + self.too_wide
    }
}

#[derive(Default)]
struct Messages {
    entries: VecDeque<Message>,
    bytes: usize,
}

impl Messages {
    fn push(&mut self, m: Message) {
        self.bytes += m.payload_bytes();
        self.entries.push_back(m);
    }

    fn remove(&mut self, i: usize) -> Message {
        let m = self.entries.remove(i).expect("已检查消息位置");
        self.bytes -= m.payload_bytes();
        m
    }

    fn retain(&mut self, mut keep: impl FnMut(&Message) -> bool) -> u64 {
        let before = self.entries.len();
        self.entries.retain(|m| {
            if keep(m) {
                true
            } else {
                self.bytes -= m.payload_bytes();
                false
            }
        });
        (before - self.entries.len()) as u64
    }
}

#[derive(Default)]
struct Keywords {
    words: Box<[Box<str>]>,
    matcher: Option<aho_corasick::AhoCorasick>,
    patterns: Option<regex::RegexSet>,
}

impl Keywords {
    fn matches(&self, text: &str) -> bool {
        let plain = match &self.matcher {
            Some(matcher) => matcher.is_match(text),
            None => self.words.iter().any(|word| text.contains(word.as_ref())),
        };
        plain || self.patterns.as_ref().is_some_and(|set| set.is_match(text))
    }

    fn replace<'a>(&mut self, words: impl IntoIterator<Item = &'a str>) -> bool {
        // 改设置时才规范化。去重前先截断，不能切开 UTF-16 代理对。
        let mut selected = [""; MAX_KEYWORDS];
        let mut len = 0;
        for raw in words {
            let mut word = raw.trim();
            let mut units = 0;
            for (i, ch) in word.char_indices() {
                units += ch.len_utf16();
                if units > KEYWORD_UNITS {
                    word = word[..i].trim_end();
                    break;
                }
            }
            if word.is_empty() || selected[..len].contains(&word) {
                continue;
            }
            selected[len] = word;
            len += 1;
            if len == MAX_KEYWORDS {
                break;
            }
        }
        let selected = &selected[..len];
        if self.words.len() == len
            && self
                .words
                .iter()
                .all(|word| selected.contains(&word.as_ref()))
        {
            return false;
        }
        // 从 Flutter 导入的长词表仅在变更时构建一次匹配器，逐条弹幕只扫描一次。
        self.matcher = if len > 20 {
            aho_corasick::AhoCorasick::new(selected).ok()
        } else {
            None
        };
        self.words = selected
            .iter()
            .map(|&word| Box::<str>::from(word))
            .collect();
        true
    }
}

pub struct Engine {
    replay: Option<replay::Replay>,
    replay_blocked: replay::Seen,
    replay_limited: replay::Seen,
    generation: u64,
    elapsed: Duration,
    motion: f64,
    keywords: Keywords,
    chat: Messages,
    chat_limit: usize,
    revision: u64,
    pending: Messages,
    active: Vec<Draw>,
    geometry: Option<tracks::Geometry>,
    counts: Counts,
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            replay: None,
            replay_blocked: replay::Seen::default(),
            replay_limited: replay::Seen::default(),
            generation: 0,
            elapsed: Duration::ZERO,
            motion: 0.,
            keywords: Keywords::default(),
            chat: Messages::default(),
            chat_limit: MAX_CHAT,
            revision: 0,
            pending: Messages::default(),
            active: Vec::new(),
            geometry: None,
            counts: Counts::default(),
        }
    }
}

impl Engine {
    /// 默认构造为外部消息模式。模拟器与外部消息共用相同的 Message、轨道及绘制批次。
    pub fn replay(density: usize, seed: u64) -> Self {
        Self {
            replay: Some(replay::Replay::new(density, seed)),
            ..Default::default()
        }
    }

    pub fn select(&mut self, generation: u64) {
        if generation <= self.generation {
            return;
        }
        self.generation = generation;
        self.chat = Messages::default();
        self.clear_screen();
        self.motion = 0.;
        self.elapsed = Duration::ZERO;
        self.revision = self.revision.wrapping_add(1);
        if let Some(replay) = &mut self.replay {
            replay.next_chat = 0;
            self.replay_blocked = replay::Seen::default();
            self.replay_limited = replay::Seen::default();
        }
    }

    /// 用户关闭弹幕或切换小窗时只清空画面。保留互动、过滤、时钟和回放去重状态。
    pub fn clear_screen(&mut self) {
        self.pending.entries.clear();
        self.pending.bytes = 0;
        self.active.clear();
        self.geometry = None;
    }

    /// 用一个词替换整个屏蔽列表。空白表示清除。
    pub fn block(&mut self, keyword: &str) {
        self.set_keywords([keyword]);
    }

    /// 保留前 MAX_KEYWORDS 个不同的非空词，每词最多 64 个 UTF-16 单元。
    /// 区分大小写，正文包含任意一词即屏蔽，不检查昵称。
    pub fn block_many(&mut self, words: &[String]) {
        self.set_keywords(words.iter().map(String::as_str));
    }

    /// 互动列表可以使用独立规则，只匹配正文，不生成轨道或保留消息。
    pub fn blocks(&self, text: &str) -> bool {
        self.keywords.matches(text)
    }

    fn set_keywords<'a>(&mut self, words: impl IntoIterator<Item = &'a str>) {
        if self.keywords.replace(words) {
            self.refilter();
        }
    }

    /// TV 正则与普通关键词分别保存。整个集合通过长度、语法和编译预算检查后
    /// 才生效。旧版的前后查找、反向引用等不支持的语法返回 false，保留原配置。
    #[must_use]
    pub fn set_patterns(&mut self, patterns: &[String]) -> bool {
        if patterns.len() > MAX_KEYWORDS
            || !patterns
                .iter()
                .all(|s| simple_live_exchange::valid_keyword(s))
        {
            return false;
        }
        if self
            .keywords
            .patterns
            .as_ref()
            .map_or(&[][..], |p| p.patterns())
            == patterns
        {
            return true;
        }
        self.keywords.patterns = if patterns.is_empty() {
            None
        } else {
            let Ok(set) = regex::RegexSetBuilder::new(patterns)
                .size_limit(1024 * 1024)
                .dfa_size_limit(1024 * 1024)
                .nest_limit(32)
                .build()
            else {
                return false;
            };
            Some(set)
        };
        self.refilter();
        true
    }

    fn refilter(&mut self) {
        if !self.keywords.words.is_empty() || self.keywords.patterns.is_some() {
            let keep = |m: &Message| !self.keywords.matches(&m.text);
            self.chat.retain(keep);
            self.counts.blocked += self.pending.retain(keep);
            self.active.retain(|d| keep(&d.message));
        }
        // 回放的重复槽位由布局重新生成。真实消息只做移除，不重排其余轨道。
        if self.replay.is_some() {
            self.geometry = None;
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn chat(&self) -> &VecDeque<Message> {
        &self.chat.entries
    }

    /// 仅限制互动历史，范围 1..=MAX_CHAT。调低立即淘汰旧行，调高只对后续消息生效。
    /// 限额跨播放代保留，不影响已在画面上或等待入场的弹幕。
    pub fn set_chat_limit(&mut self, limit: usize) {
        self.chat_limit = limit.clamp(1, MAX_CHAT);
        if self.chat.entries.len() > self.chat_limit {
            self.trim_chat();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn chat_revision(&self) -> u64 {
        self.revision
    }
    /// 真实站点没有到期弹幕时可以复用上一次空画面。新代仍需一次清屏；
    /// 互动历史、被屏蔽的消息和未来时间的输入不会单独触发动画。
    pub fn screen_due(&self, now: Duration, generation: u64) -> bool {
        if generation != self.generation {
            return generation > self.generation;
        }
        !self.active.is_empty()
            || self.replay.is_some_and(|r| r.density > 0)
            || self.pending.entries.iter().any(|m| m.at <= now)
    }

    pub fn queued(&self) -> usize {
        self.pending.entries.len()
    }
    /// 宿主先提交消息，只为通过过滤的文本批量测量宽度。
    pub fn pending_messages(&self) -> impl Iterator<Item = &Message> {
        self.pending.entries.iter()
    }
    pub fn counts(&self) -> Counts {
        self.counts
    }
    pub fn active(&self) -> &[Draw] {
        &self.active
    }

    fn accept(&mut self, message: &Message, simulated: bool) -> bool {
        if message.generation != self.generation {
            self.counts.stale += 1;
        } else if !message.valid() {
            self.counts.invalid += 1;
        } else if self.keywords.matches(&message.text) {
            if !simulated || self.replay_blocked.first(message.id) {
                self.counts.blocked += 1;
            }
        } else {
            return true;
        }
        false
    }

    fn remember(&mut self, m: Message) {
        self.chat.push(m);
        self.trim_chat();
        self.revision = self.revision.wrapping_add(1);
    }

    fn trim_chat(&mut self) {
        while self.chat.entries.len() > self.chat_limit || self.chat.bytes > CHAT_BYTES {
            self.chat.remove(0);
            self.counts.chat_evicted += 1;
        }
    }

    fn expire(&mut self, now: Duration) {
        self.counts.expired += self.pending.retain(|m| now.saturating_sub(m.at) <= LATE);
    }

    /// 返回本次已检查的条数。调用者保留后缀，下次最多再提供 MAX_BATCH 条。
    #[must_use]
    pub fn ingest(&mut self, now: Duration, messages: &[Message]) -> usize {
        self.ingest_with_overlay(now, messages, Screen::Colored)
    }

    /// 画面开关不影响互动列表。关闭期间收到的消息不会在重新开启后补播。
    #[must_use]
    pub fn ingest_with_overlay(
        &mut self,
        now: Duration,
        messages: &[Message],
        screen: Screen,
    ) -> usize {
        self.expire(now);
        for m in messages.iter().take(MAX_BATCH) {
            if !self.accept(m, false) {
                continue;
            }
            self.remember(m.clone());
            if screen == Screen::Hidden {
                continue;
            }
            if now.saturating_sub(m.at) > LATE {
                self.counts.expired += 1;
                continue;
            }
            // 字节限制可能要求一次淘汰多条。先确保能腾出足够空间，避免在
            // 新消息最终仍会被拒绝时先删掉低优先级消息。只超条数时至多淘汰一条。
            let need = (self.pending.bytes + m.payload_bytes()).saturating_sub(QUEUE_BYTES);
            if need > 0 {
                let available: usize = self
                    .pending
                    .entries
                    .iter()
                    .filter(|old| old.priority < m.priority)
                    .map(Message::payload_bytes)
                    .sum();
                if available < need {
                    self.counts.overflow += 1;
                    continue;
                }
            }
            while self.queued() >= MAX_PENDING
                || self.pending.bytes + m.payload_bytes() > QUEUE_BYTES
            {
                let Some((i, old)) = self
                    .pending
                    .entries
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, old)| old.priority)
                else {
                    break;
                };
                if old.priority >= m.priority {
                    break;
                }
                self.pending.remove(i);
                self.counts.overflow += 1;
            }
            if self.queued() >= MAX_PENDING || self.pending.bytes + m.payload_bytes() > QUEUE_BYTES
            {
                self.counts.overflow += 1;
            } else {
                let mut queued = m.clone();
                if screen == Screen::White {
                    queued.style.rgb = 0xffffff;
                }
                self.pending.push(queued);
            }
        }
        messages.len().min(MAX_BATCH)
    }
}
