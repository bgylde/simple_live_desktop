//! 每路直播的独立连接。网络层不重试，不接触会话代号或解码器。

#![forbid(unsafe_code)]

mod hls;
mod public;
mod source;
mod stream;

pub use source::LiveStream;
use std::{error::Error, fmt};
pub use stream::{Container, Stream};

const INVALID: NetError = NetError::new("invalid_input", None);

/// 只给出固定原因，不携带解析错误、域名或 Location 内容。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reject {
    Format,
    Protocol,
    Origin,
    Domain,
    Port,
    Path,
    Limit,
}

impl Reject {
    fn name(self) -> &'static str {
        match self {
            Self::Format => "redirect_format",
            Self::Protocol => "redirect_protocol",
            Self::Origin => "redirect_origin",
            Self::Domain => "redirect_domain",
            Self::Port => "redirect_port",
            Self::Path => "redirect_path",
            Self::Limit => "redirect_limit",
        }
    }
}

/// 错误只保存可公开的类别及 HTTP 状态，不保留原始请求、地址或服务端返回文本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetError {
    kind: &'static str,
    code: Option<i32>,
    redirect: Option<Reject>,
}

impl NetError {
    const fn new(kind: &'static str, code: Option<i32>) -> Self {
        Self {
            kind,
            code,
            redirect: None,
        }
    }

    fn rejected(code: u16, reason: Reject) -> Self {
        Self {
            kind: "invalid_input",
            code: Some(i32::from(code)),
            redirect: Some(reason),
        }
    }

    pub(crate) const fn rejected_address() -> Self {
        Self {
            kind: "invalid_input",
            code: None,
            redirect: Some(Reject::Domain),
        }
    }

    pub fn kind(self) -> &'static str {
        self.kind
    }
    pub fn code(self) -> Option<i32> {
        self.code
    }

    /// 拒绝跳转仍属于 invalid_input，不能作为网络中断重试。
    pub fn redirect_reason(self) -> Option<&'static str> {
        self.redirect.map(Reject::name)
    }
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind)?;
        if let Some(reason) = self.redirect_reason() {
            write!(f, " {reason}")?;
        }
        if let Some(code) = self.code {
            write!(f, " (HTTP {code})")?;
        }
        Ok(())
    }
}

impl Error for NetError {}
