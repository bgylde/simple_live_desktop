//! 虎牙 GameEventMessageBoardPanel。分组和 WUP 都绑定主播 UID（TT_PROFILE_INFO.lp）。
use super::{Field, Reader, integer};
use crate::{
    Error, protocol,
    super_chat::pinned::{Amount, Card},
};
use std::{collections::VecDeque, sync::Arc};

pub(super) const URI: i64 = 2_001_314;
const METHOD: &[u8] = b"getHeadLineMessageBoard";
const MAX_IDS: usize = 2048;

pub(crate) struct Headlines {
    presenter: u64,
    group: String,
    connected: bool,
    // 一次进房内的重连复用去重表。失效的卡片也不能被旧面板重新激活。
    seen: VecDeque<u64>,
    pending: Option<Arc<[u8]>>,
}

impl Headlines {
    pub fn presenter(&self) -> u64 {
        self.presenter
    }

    pub fn new(presenter: u64) -> Option<Self> {
        if presenter == 0 || presenter > i64::MAX as u64 {
            return None;
        }
        Some(Self {
            presenter,
            group: format!("live:{presenter}"),
            connected: false,
            seen: VecDeque::new(),
            pending: None,
        })
    }

    /// 普通弹幕沿用频道注册。这里只订阅 live 分组，避免双收 chat。
    pub fn subscription(&mut self) -> Vec<u8> {
        self.connected = true;
        let mut groups = vec![0x09, 0, 1];
        string(&mut groups, 0, self.group.as_bytes());
        let mut frame = vec![0, 16];
        blob(&mut frame, 1, &groups);
        frame
    }

    /// 在当前房间的频道注册成功后发起一次 WUP。保留本次请求对象，不能用相同字节代替。
    pub fn request(&mut self) -> Arc<[u8]> {
        let mut req = vec![0x0a];
        integer(&mut req, 0, self.presenter);
        string(&mut req, 1, b"");
        // 匿名 UserId，只有 tag 3 的 UA 非空。
        req.extend([0x2a, 0x0c, 0x16, 0, 0x26, 0]);
        string(&mut req, 3, b"webh5&0.1.0&websocket");
        req.extend([0x46, 0, 0x5c, 0x66, 0, 0x76, 0, 0x0b]);
        integer(&mut req, 3, 0);
        integer(&mut req, 4, 10);
        req.push(0x0b);
        let mut args = vec![0x08, 0, 1];
        string(&mut args, 0, b"tReq");
        blob(&mut args, 1, &req);
        // WUPv3、普通请求、requestId=1，末尾两个空 map 为 context/status。
        let mut packet = vec![0; 4];
        packet.extend([0x10, 3, 0x2c, 0x3c, 0x40, 1]);
        string(&mut packet, 5, b"wupui");
        string(&mut packet, 6, METHOD);
        blob(&mut packet, 7, &args);
        integer(&mut packet, 8, 8000);
        packet.extend([0x98, 0x0c, 0xa8, 0x0c]);
        let size = packet.len() as u32;
        packet[..4].copy_from_slice(&size.to_be_bytes());
        let request: Arc<[u8]> = packet.into();
        self.pending = Some(request.clone());
        request
    }

    pub fn disconnect(&mut self) {
        self.connected = false;
        self.pending = None;
    }

    pub fn initial(
        &mut self,
        request: &Arc<[u8]>,
        bytes: &[u8],
        now: u64,
        emit: impl FnMut(Card),
    ) -> Result<(), Error> {
        if !self
            .pending
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, request))
        {
            return Err(Error::Cancelled);
        }
        self.pending = None;
        let panel = response_panel(bytes).ok_or(Error::Protocol)?;
        self.panel(panel, now, emit)
    }

    /// 由频道解码器传入推送体。cmd7 的分组在 push.tag4，cmd22 在批次 tag0。
    pub fn push(
        &mut self,
        command: i64,
        push: &[u8],
        uri: i64,
        payload: &[u8],
        now: u64,
        emit: impl FnMut(Card),
    ) {
        if !self.connected || uri != URI {
            return;
        }
        let group = match command {
            7 => Reader(push).bytes(4),
            22 => Reader(push).bytes(0),
            _ => return,
        };
        if group == Some(self.group.as_bytes()) {
            // 损坏的头条不能中断同批的普通弹幕。
            let _ = self.panel(payload, now, emit);
        }
    }

    fn panel(&mut self, body: &[u8], now: u64, mut emit: impl FnMut(Card)) -> Result<(), Error> {
        let Some(Field::List(rows)) = Reader(body).find(1) else {
            return Err(Error::Protocol);
        };
        let mut rows = Reader(rows);
        while !rows.0.is_empty() {
            let Some((0, Field::Record(row))) = rows.field(0) else {
                return Err(Error::Protocol);
            };
            let Some(id) = positive(row, 9) else { continue };
            if self.seen.contains(&id) {
                continue;
            }
            if let Some(card) = headline(row, id, now) {
                if self.seen.len() == MAX_IDS {
                    self.seen.pop_front();
                }
                self.seen.push_back(id);
                emit(card);
            }
        }
        Ok(())
    }
}

fn positive(row: &[u8], tag: u8) -> Option<u64> {
    let value = Reader(row).int(tag)?;
    (value > 0).then_some(value as u64)
}

fn headline(row: &[u8], id: u64, now: u64) -> Option<Card> {
    let total = positive(row, 4)?;
    let remaining = positive(row, 5)?.min(total);
    if total > i32::MAX as u64 {
        return None;
    }
    let user = match Reader(row).find(0) {
        Some(Field::Record(sender)) => label(sender, 64),
        _ => None,
    }
    .unwrap_or_else(|| "虎牙用户".into());
    let (color, bottom_color) = match Reader(row).int(11) {
        Some(2) => (0xede9fe, 0x7c3aed),
        Some(3) => (0xffedd5, 0xc2410c),
        Some(4) => (0xfef3c7, 0xa16207),
        _ => (0xdbeafe, 0x2563eb),
    };
    // 只使用 iCostPay，iCost (tag 2) 没有可确认的货币语义。
    let cost = Reader(row).int(12).and_then(|n| u64::try_from(n).ok());
    Some(Card {
        id: Some(id.to_string()),
        user,
        text: label(row, 512)?,
        placeholder: false,
        amount: Amount::HuyaHundredths(cost),
        display_from: now.checked_sub(total - remaining)?,
        end_time: Some(now.checked_add(remaining)?),
        color,
        bottom_color,
    })
}

fn label(row: &[u8], limit: usize) -> Option<String> {
    let raw = std::str::from_utf8(Reader(row).bytes(1)?).ok()?;
    let mut rest = raw.trim();
    let chars = std::iter::from_fn(|| {
        let next = rest.chars().next()?;
        rest = &rest[next.len_utf8()..];
        if next == '&'
            && let Some(end) = rest.as_bytes().iter().take(12).position(|&b| b == b';')
            && let Some(decoded) = entity(&rest[..end])
        {
            rest = &rest[end + 1..];
            return Some(decoded);
        }
        Some(next)
    });
    protocol::clean_chars(chars, limit)
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let digits = name.strip_prefix('#')?;
            let n = if let Some(hex) = digits.strip_prefix(['x', 'X']) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                digits.parse().ok()?
            };
            char::from_u32(n)
        }
    }
}

fn string(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) {
    out.extend([tag << 4 | 6, bytes.len() as u8]);
    out.extend_from_slice(bytes);
}

fn blob(out: &mut Vec<u8>, tag: u8, data: &[u8]) {
    out.extend([tag << 4 | 13, 0]);
    integer(out, 0, data.len() as u64);
    out.extend_from_slice(data);
}

// WUP 的参数和状态都是小型 map；独立查找目标键，不能假设 tRsp 是第一项。
fn map_value<'a>(mut reader: Reader<'a>, tag: u8, key: &[u8]) -> Option<Option<&'a [u8]>> {
    if reader.header()? != (tag, 8) {
        return None;
    }
    let count = reader.length()?;
    if count > 1024 {
        return None;
    }
    let mut found = None;
    for _ in 0..count {
        let (0, Field::Bytes(name)) = reader.field(0)? else {
            return None;
        };
        let (1, Field::Bytes(value)) = reader.field(0)? else {
            return None;
        };
        if name == key && found.replace(value).is_some() {
            return None;
        }
    }
    Some(found)
}

fn response_panel(bytes: &[u8]) -> Option<&[u8]> {
    let (size, packet) = bytes.split_at_checked(4)?;
    if u32::from_be_bytes(size.try_into().ok()?) as usize != bytes.len()
        || bytes.len() > protocol::MAX_WIRE
        || Reader(packet).int(1)? != 3
        || Reader(packet).int(4)? != 1
        || Reader(packet).bytes(5)? != b"wupui"
        || Reader(packet).bytes(6)? != METHOD
    {
        return None;
    }
    let mut status = Reader(packet);
    while !status.0.is_empty() && status.0[0] >> 4 < 10 {
        status.field(0)?;
    }
    if !status.0.is_empty()
        && map_value(status, 10, b"STATUS_RESULT_CODE")?.is_some_and(|code| code != b"0")
    {
        return None;
    }
    let args = Reader(packet).bytes(7)?;
    let response = map_value(Reader(args), 0, b"tRsp")??;
    let Field::Record(body) = Reader(response).find(0)? else {
        return None;
    };
    let Field::Record(panel) = Reader(body).find(1)? else {
        return None;
    };
    Some(panel)
}

#[cfg(test)]
pub(crate) mod tests;
