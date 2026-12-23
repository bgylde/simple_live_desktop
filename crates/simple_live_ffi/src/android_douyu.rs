use simple_live_chat::{DouyuAction as Action, DouyuHost};

#[derive(uniffi::Enum)]
pub enum DouyuAction {
    Open { id: i64 },
    Send { id: i64, bytes: Vec<u8> },
    Close { id: i64 },
}

#[derive(uniffi::Object)]
pub struct AndroidDouyu(pub(crate) DouyuHost);

#[uniffi::export]
impl AndroidDouyu {
    /// 只返回固定的官方 WSS 端点，不接收外部地址或额外请求头。
    pub fn endpoint(&self) -> String {
        DouyuHost::ENDPOINT.to_owned()
    }

    pub fn max_frame(&self) -> i32 {
        DouyuHost::MAX_FRAME as i32
    }

    /// 仅在独占的后台线程等待命令。空值表示无需再等待，立即关连接。
    pub fn next_action(&self) -> Option<DouyuAction> {
        self.0.next_action().map(|action| match action {
            Action::Open(id) => DouyuAction::Open { id },
            Action::Send(id, bytes) => DouyuAction::Send { id, bytes },
            Action::Close(id) => DouyuAction::Close { id },
        })
    }

    pub fn opened(&self, id: i64) {
        self.0.opened(id);
    }

    pub fn binary(&self, id: i64, bytes: Vec<u8>) {
        self.0.binary(id, bytes);
    }

    pub fn closed(&self, id: i64, code: i32) {
        self.0.closed(id, code.try_into().unwrap_or(1008));
    }

    pub fn failed(&self, id: i64, status: i32, protocol_error: bool) {
        self.0
            .failed(id, status.try_into().unwrap_or(400), protocol_error);
    }
}
