//! 需要系统 TLS 的宿主只交换斗鱼 WSS 帧。每次重连清空旧连接的准入状态。
use super::{
    Activity, Error, Events, Message, OPEN, Push, PushSocket, State, protocol, tungstenite,
};
use std::sync::{Mutex, mpsc};
use tokio::{sync::mpsc as inbox, time::timeout};

/// 仅传递必要命令，不实现 Debug，避免记录请求载荷。
pub enum Action {
    Open(i64),
    Send(i64, Vec<u8>),
    Close(i64),
}

type Frame = Result<Option<tungstenite::Bytes>, Error>;

/// 控制命令只由一个宿主后台线程阻塞读取。帧由 WSS 回调线程投递。
pub struct DouyuHost {
    actions: Mutex<mpsc::Receiver<Action>>,
    incoming: inbox::Sender<(i64, Frame)>,
}

pub(crate) struct Channel {
    pub(super) recover: bool,
    attempt: i64,
    actions: mpsc::SyncSender<Action>,
    incoming: inbox::Receiver<(i64, Frame)>,
}

pub(crate) fn pair(recover: bool) -> (DouyuHost, Channel) {
    // 允许连续写入打开、注册、加入分组、心跳、关闭。传输层故障时禁止无限堆积。
    let (actions, commands) = mpsc::sync_channel(8);
    // 读入最多四个完整二进制消息，每个不超过 1 MiB。阻塞宿主读取线程实施背压。
    let (input, incoming) = inbox::channel(4);
    (
        DouyuHost {
            actions: Mutex::new(commands),
            incoming: input,
        },
        Channel {
            recover,
            attempt: 0,
            actions,
            incoming,
        },
    )
}

impl DouyuHost {
    pub const ENDPOINT: &'static str = super::DOUYU;
    pub const MAX_FRAME: usize = protocol::MAX_WIRE;

    pub fn next_action(&self) -> Option<Action> {
        self.actions.try_lock().ok()?.recv().ok()
    }

    fn post(&self, id: i64, value: Frame) {
        // 仅从宿主网络线程调用。订阅销毁时接收端立即关闭，解除背压。
        let _ = self.incoming.blocking_send((id, value));
    }

    pub fn opened(&self, id: i64) {
        self.post(id, Ok(None));
    }

    pub fn binary(&self, id: i64, bytes: Vec<u8>) {
        let frame = if bytes.len() <= Self::MAX_FRAME {
            Ok(Some(bytes.into()))
        } else {
            Err(Error::Protocol)
        };
        self.post(id, frame);
    }

    pub fn closed(&self, id: i64, code: u16) {
        self.post(id, Err(super::close_error(code)));
    }

    pub fn failed(&self, id: i64, status: u16, protocol_error: bool) {
        let error = match (status, protocol_error) {
            (0, true) => Error::Protocol,
            (0, false) => Error::Network,
            (status, _) => super::upgrade_error(status),
        };
        self.post(id, Err(error));
    }
}

impl Channel {
    pub(super) async fn run(
        mut self,
        room: u64,
        events: &Events,
        mut recovery: super::Recovery,
    ) -> Result<(), Error> {
        let mut attempts = 0;
        loop {
            self.attempt = self.attempt.checked_add(1).ok_or(Error::Unavailable)?;
            self.command(Action::Open(self.attempt))?;
            let opening = async {
                if self.read().await?.is_some() {
                    return Err(Error::Protocol);
                }
                super::open_douyu(&mut self, room, events, &mut recovery).await
            };
            let (error, stable) = match timeout(OPEN, opening).await {
                Ok(Ok(())) => {
                    events.set_state(State::Connected);
                    let mut activity = Activity::new();
                    let error = super::listen_push(
                        &mut self,
                        events,
                        &Push::Douyu(room),
                        &mut activity,
                        &mut recovery,
                    )
                    .await;
                    (error, activity.stable)
                }
                Ok(Err(error)) => (error, false),
                Err(_) => (Error::Timeout, false),
            };
            recovery.disconnect();
            self.command(Action::Close(self.attempt))?;
            super::retry_push(events, &mut attempts, error, stable).await?;
        }
    }

    fn command(&self, action: Action) -> Result<(), Error> {
        self.actions
            .try_send(action)
            .map_err(|_| Error::Unavailable)
    }
}

impl PushSocket for Channel {
    async fn write(&mut self, message: Message) -> Result<(), Error> {
        let Message::Binary(payload) = message else {
            return Err(Error::Protocol);
        };
        self.command(Action::Send(self.attempt, payload.to_vec()))
    }

    async fn read(&mut self) -> Frame {
        while let Some((attempt, frame)) = self.incoming.recv().await {
            if self.attempt == attempt {
                return frame;
            }
        }
        Err(Error::Cancelled)
    }
}
