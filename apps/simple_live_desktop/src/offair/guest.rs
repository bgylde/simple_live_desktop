//! 斗鱼公开详情的访客订阅。仅由用户主动启停，不创建媒体会话，不持久化消息。
use super::*;
use simple_live_chat::{Chat, Message, State};
use simple_live_store::PlayerDefaults;
use std::{collections::VecDeque, time::Duration};
mod transcript;
pub(crate) use transcript::Transcript;

struct Row {
    text: gpui::SharedString,
    name_end: usize,
    emotes: simple_live_chat::Emotes,
}

pub(super) struct Guest {
    preferences: Option<PlayerDefaults>,
    block_emotes: bool,
    session: Option<(Arc<()>, Chat)>,
    state: Option<State>,
    rows: VecDeque<Row>,
    stale: bool,
    received: u64,
}

impl Guest {
    pub(super) fn load(store: &simple_live_store::Store) -> Self {
        use simple_live_store::{PREFERENCE_BYTES, PREFERENCES};
        let mut guest = Self::new(store.player_defaults().ok());
        guest.block_emotes = store
            .setting(PREFERENCES)
            .ok()
            .flatten()
            .filter(|s| s.len() <= PREFERENCE_BYTES)
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v["danmaku"]["block_emotes"].as_bool())
            .unwrap_or(false);
        guest
    }

    fn new(preferences: Option<PlayerDefaults>) -> Self {
        Self {
            preferences,
            block_emotes: false,
            session: None,
            state: None,
            rows: VecDeque::new(),
            stale: false,
            received: 0,
        }
    }

    pub(super) fn invalidate(&mut self) {
        // 重新查询可能返回访问拒绝。刷新前先取消旧连接，失败后不复用原有授权。
        self.close();
        self.stale = true;
    }

    fn close(&mut self) {
        self.session = None;
        self.state = None;
        self.rows.clear();
        self.received = 0;
    }

    pub(super) fn showing(&self) -> bool {
        self.state.is_some() || !self.rows.is_empty()
    }

    pub(super) fn stale(&self) -> bool {
        self.stale
    }

    pub(super) fn enabled(&self) -> bool {
        !self.stale && self.preferences.is_some()
    }

    pub(super) fn label(&self) -> &'static str {
        if self.showing() {
            "关闭互动"
        } else {
            "查看互动"
        }
    }

    pub(super) fn status(&self) -> String {
        if self.stale {
            return "请刷新房间信息".into();
        }
        if self.preferences.is_none() {
            return "屏蔽词读取失败，互动已停用".into();
        }
        match self.state {
            None if !self.rows.is_empty() => String::new(),
            None => "播放需站点验证".into(),
            Some(State::Connecting) => "正在连接弹幕…".into(),
            Some(State::Reconnecting) => "正在重连弹幕…".into(),
            Some(State::Connected) if self.rows.is_empty() => "已连接，等待弹幕".into(),
            Some(State::Connected) => String::new(),
            Some(State::Failed(error)) => error.to_string(),
        }
    }

    fn push(&mut self, message: Message) -> bool {
        let Some(prefs) = &self.preferences else {
            return false;
        };
        let Message::Danmaku {
            user, text, emotes, ..
        } = message
        else {
            return false;
        };
        if self.block_emotes && emotes.blockable {
            return false;
        }
        if prefs
            .keywords
            .iter()
            .any(|word| text.contains(word) || user.contains(word))
        {
            return false;
        }
        let limit = usize::from(prefs.limit);
        if limit == 0 {
            return false;
        }
        if self.rows.len() >= limit {
            self.rows.pop_front();
        }
        self.received = self.received.saturating_add(1);
        self.rows.push_back(Row {
            name_end: user.len(),
            emotes,
            text: format!("{user}  {text}").into(),
        });
        true
    }

    // session 与接收端同寿命，旧计时器不能消费新房间或同房重连后的消息。
    fn poll(&mut self, token: &Arc<()>) -> Option<bool> {
        let (current, chat) = self.session.as_ref()?;
        if !Arc::ptr_eq(current, token) {
            return None;
        }
        let state = chat.state();
        let mut changed = self.state.replace(state) != Some(state);
        for _ in 0..64 {
            let Some(message) = self.session.as_ref()?.1.try_recv() else {
                break;
            };
            changed |= self.push(message);
        }
        if matches!(state, State::Failed(_)) {
            self.session = None;
        }
        Some(changed)
    }

    pub(super) fn toggle(&mut self, id: &str, offline: bool, cx: &mut Context<Home>) {
        if self.showing() {
            self.close();
            marker("preview_chat_closed");
            return;
        }
        if !self.enabled() {
            return;
        }
        if offline {
            // 只有显式启用离线合成房间才可到达。离线分支永不创建站点连接。
            if std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_GUEST_SCROLL").is_some_and(|s| s == "1")
            {
                for i in 1..=60 {
                    self.push(Message::Danmaku {
                        emotes: Default::default(),
                        user: format!("模拟观众 {i}"),
                        text: "测试自动换行和向上阅读时保留每条消息的位置。".repeat(3),
                        color: 0xffffff,
                        placement: Default::default(),
                    });
                }
            }
            self.push(Message::Danmaku {
                emotes: Default::default(),
                user: "模拟观众".into(),
                text: "离线互动样本".into(),
                color: 0xffffff,
                placement: Default::default(),
            });
            return;
        }
        let chat = match Chat::douyu(id) {
            Ok(chat) => chat,
            Err(error) => {
                self.state = Some(State::Failed(error));
                return;
            }
        };
        let token = Arc::new(());
        self.session = Some((token.clone(), chat));
        self.state = Some(State::Connecting);
        cx.spawn(async move |home, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let Ok(Some(true)) = home.update(cx, |home, cx| {
                    let guest = home.offair.as_mut()?.guest.as_mut()?;
                    if guest.poll(&token)? {
                        cx.notify();
                    }
                    Some(guest.session.is_some())
                }) else {
                    break;
                };
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "斗鱼公开推荐或搜索的详情和匿名只读弹幕，不取流、不输出房间或消息"]
    fn public_douyu_preview_chat() -> anyhow::Result<()> {
        use simple_live_sites::Douyu;
        use std::time::Instant;
        let stop = AtomicBool::new(false);
        let search = std::env::var("SIMPLE_LIVE_DESKTOP_DOUYU_SEARCH").as_deref() == Ok("1");
        let page = if search {
            Douyu.search("英雄联盟", 1, &stop)?
        } else {
            Douyu.recommend(1, &stop)?
        };
        let mut live = page.rooms.iter().filter(|room| room.live);
        let selected = if search {
            live.max_by_key(|room| room.online)
        } else {
            live.next()
        };
        let Some(first) = selected else {
            anyhow::bail!("无公开在播房间");
        };
        // 只验访客消息缓冲和退出。公开房间现在可能下发线路，不能以取流失败为前提。
        let room = Douyu.room_detail(&first.id, &stop)?;
        anyhow::ensure!(room.live && room.site == "douyu" && room.id == first.id);
        let mut guest = Guest::new(Some(PlayerDefaults::default()));
        let token = Arc::new(());
        let start = Instant::now();
        guest.session = Some((token.clone(), Chat::douyu(&room.id)?));
        while start.elapsed() < Duration::from_secs(4) {
            if guest.poll(&token).is_none() || !guest.rows.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let count = guest.rows.len();
        let connected = guest.state == Some(State::Connected);
        let elapsed_ms = start.elapsed().as_millis();
        guest.invalidate();
        let cleared = guest.session.is_none()
            && guest.poll(&token).is_none()
            && guest.rows.is_empty()
            && !guest.enabled()
            && !guest.showing();
        eprintln!(
            "guest_only=true search={search} connected={connected} accepted={count} elapsed_ms={elapsed_ms} cleared={cleared}"
        );
        anyhow::ensure!(connected && count > 0 && cleared);
        Ok(())
    }

    #[test]
    fn preview_applies_image_filter_from_player_preferences() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = simple_live_store::Store::open(dir.path().join("preview.db"))?;
        store.set_setting(
            simple_live_store::PREFERENCES,
            r#"{"danmaku":{"block_emotes":true}}"#,
        )?;
        let db = Arc::new(Mutex::new(store));
        let Resolution::OffAir(mut detail) =
            preview_fixture(&db, platform("douyu").unwrap(), &AtomicBool::new(false))?
        else {
            panic!()
        };
        let guest = detail.guest.as_mut().unwrap();
        let mut emotes = simple_live_chat::Emotes::default();
        emotes.blockable = true;
        assert!(!guest.push(Message::Danmaku {
            user: "昵称".into(),
            text: "[比心]".into(),
            emotes,
            color: 0xffffff,
            placement: Default::default()
        }));
        assert!(guest.push(Message::Danmaku {
            user: "昵称".into(),
            text: "🙂[比心]尾".into(),
            emotes: Default::default(),
            placement: Default::default(),
            color: 0xffffff,
        }));
        let row = guest.rows.back().unwrap();
        assert_eq!(&*row.text, "昵称  🙂[比心]尾");
        assert_eq!(&row.text[row.name_end + 2..], "🙂[比心]尾");
        Ok(())
    }

    #[test]
    fn read_only_panel_filters_before_buffering_and_drops_old_messages() {
        let line = |text: String| Message::Danmaku {
            emotes: Default::default(),
            user: "样本".into(),
            text,
            color: 0xffffff,
            placement: Default::default(),
        };
        let mut guest = Guest::new(Some(PlayerDefaults {
            keywords: vec!["忽略".into()],
            limit: 40,
            ..Default::default()
        }));
        assert!(!guest.push(line("需要忽略".into())));
        for i in 0..50 {
            assert!(guest.push(line(i.to_string())));
        }
        assert_eq!(guest.rows.len(), 40);
        assert_eq!(guest.received, 50);
        assert!(guest.rows.front().unwrap().text.ends_with("10"));
        assert!(guest.rows.back().unwrap().text.ends_with("49"));
        guest.state = Some(State::Connected);
        guest.invalidate();
        assert!(guest.stale && !guest.showing() && guest.rows.is_empty());
        assert!(!Guest::new(None).push(line("测试".into())));
    }
}
