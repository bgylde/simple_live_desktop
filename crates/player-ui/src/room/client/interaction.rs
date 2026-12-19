//! 每个公开直播间只保留计数和连接状态。视频换线时 WSS 仍属于同一房间。
//! 不记录房间号、用户名、文本、热度值、握手内容或播放地址。
use serde_json::{Value, json};
use simple_live_chat::{Error, State};

#[derive(Clone, Copy, Default)]
pub(in crate::room) struct Interaction {
    state: Option<(Option<State>, u64)>,
    pub(super) connected: bool,
    pub(super) messages: u64,
    pub(super) admitted: u64,
    top: u64,
    bottom: u64,
    pub(super) paid: u64,
    pub(super) popularity_updates: u64,
}

impl Interaction {
    pub(super) fn placement(
        &mut self,
        position: simple_live_chat::Placement,
    ) -> simple_live_danmaku::Kind {
        use simple_live_chat::Placement;
        use simple_live_danmaku::Kind;
        self.messages += 1;
        match position {
            Placement::Scroll => Kind::Scroll,
            Placement::Top => {
                self.top += 1;
                Kind::Top
            }
            Placement::Bottom => {
                self.bottom += 1;
                Kind::Bottom
            }
        }
    }

    pub(super) fn observe(&mut self, current: (Option<State>, u64)) -> bool {
        if self.state == Some(current) {
            return false;
        }
        self.connected |= current.0 == Some(State::Connected);
        self.state = Some(current);
        true
    }

    pub(in crate::room) fn json(self) -> Value {
        let (state, dropped) = self.state.unwrap_or_default();
        let status = match state {
            None if self.state.is_none() => "pending",
            None => "unavailable",
            Some(State::Connecting) => "connecting",
            Some(State::Connected) => "connected",
            Some(State::Reconnecting) => "reconnecting",
            Some(State::Failed(e)) => match e {
                Error::Denied => "denied",
                Error::Protocol => "protocol",
                Error::Timeout => "timeout",
                Error::Network => "network",
                Error::InvalidRoom => "invalid_room",
                Error::Unavailable => "unavailable",
                Error::Cancelled => "cancelled",
            },
        };
        json!({
            "state": status, "connected_observed": self.connected,
            "messages": self.messages, "top": self.top, "bottom": self.bottom, "admitted": self.admitted,
            "super_chats": self.paid, "popularity_updates": self.popularity_updates,
            "queue_drops": dropped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_live_position_without_counting_heat_or_super_chat() {
        let mut stats = Interaction::default();
        use simple_live_chat::Placement;
        use simple_live_danmaku::Kind;
        for (position, kind) in [
            (Placement::Scroll, Kind::Scroll),
            (Placement::Top, Kind::Top),
            (Placement::Bottom, Kind::Bottom),
        ] {
            assert_eq!(stats.placement(position), kind);
        }
        let json = stats.json();
        assert_eq!(json["messages"], 3);
        assert_eq!(json["top"], 1);
        assert_eq!(json["bottom"], 1);
        assert_eq!(json["admitted"], 0);
    }

    #[test]
    fn observations_are_scoped_to_room_and_heartbeats_are_not_messages() {
        let mut stats = Interaction::default();
        assert_eq!(stats.json()["state"], "pending");
        assert!(stats.observe((Some(State::Connected), 0)));
        assert!(!stats.observe((Some(State::Connected), 0)));
        stats.popularity_updates = 2;
        stats.paid = 1;
        assert_eq!(stats.json()["messages"], 0);
        assert!(stats.observe((Some(State::Connected), 1)));
        assert!(stats.observe((Some(State::Reconnecting), 1)));
        assert_eq!(stats.json()["connected_observed"], true);
        assert_eq!(stats.json()["queue_drops"], 1);
        assert!(stats.observe((Some(State::Failed(Error::Denied)), 1)));
        assert_eq!(stats.json()["state"], "denied");
        let mut next = Interaction::default();
        assert!(next.observe((None, 0)));
        assert_eq!(next.json()["connected_observed"], false);
        assert_eq!(next.json()["state"], "unavailable");
    }
}
