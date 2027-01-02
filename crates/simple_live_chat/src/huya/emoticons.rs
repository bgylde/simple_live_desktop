use super::{Field, Reader, integer};

// TUP3 请求的 tReq 只带游客 UA 与场景编号。
pub(crate) fn emoticon_request() -> Vec<u8> {
    fn string(bytes: &mut Vec<u8>, tag: u8, text: &str) {
        bytes.extend([(tag << 4) | 6, text.len() as u8]);
        bytes.extend(text.as_bytes());
    }
    fn blob(bytes: &mut Vec<u8>, tag: u8, value: &[u8]) {
        bytes.extend([(tag << 4) | 13, 0]);
        integer(bytes, 0, value.len() as u64);
        bytes.extend(value);
    }
    let mut request = vec![0x0a, 0x0a, 0x0c, 0x16, 0, 0x26, 0];
    string(&mut request, 3, "webh5&0.1.0&websocket");
    request.extend([
        0x46, 0, 0x5c, 0x66, 0, 0x76, 0, 0x0b, 0x1c, 0x2c, 0x30, 1, 0x0b,
    ]);
    let mut body = vec![8, 0, 1];
    string(&mut body, 0, "tReq");
    blob(&mut body, 1, &request);
    let mut packet = vec![0, 0, 0, 0, 0x10, 3, 0x2c, 0x3c, 0x40, 1];
    string(&mut packet, 5, "wupui");
    string(&mut packet, 6, "getExpressionEmoticonPackage");
    blob(&mut packet, 7, &body);
    packet.extend([0x8c, 0x98, 0x0c, 0xa8, 0x0c]);
    let size = packet.len() as u32;
    packet[..4].copy_from_slice(&size.to_be_bytes());
    packet
}
fn records(data: &[u8], tag: u8) -> impl Iterator<Item = &[u8]> {
    let mut list = Reader(match Reader(data).find(tag) {
        Some(Field::List(bytes)) => bytes,
        _ => &[],
    });
    std::iter::from_fn(move || match list.field(0)? {
        (_, Field::Record(row)) => Some(row),
        _ => None,
    })
}
fn text(data: &[u8], tag: u8) -> Option<&str> {
    std::str::from_utf8(Reader(data).bytes(tag)?)
        .ok()
        .map(str::trim)
}

pub(crate) fn emoticons(data: &[u8]) -> Option<Vec<(String, String)>> {
    if u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize != data.len() {
        return None;
    }
    let Field::Map(fields) = Reader(Reader(&data[4..]).bytes(7)?).find(0)? else {
        return None;
    };
    let mut fields = Reader(fields);
    let response = loop {
        let (_, Field::Bytes(key)) = fields.field(0)? else {
            return None;
        };
        let (_, Field::Bytes(value)) = fields.field(0)? else {
            return None;
        };
        if key == b"tRsp" {
            break value;
        }
    };
    let Field::Record(result) = Reader(response).find(0)? else {
        return None;
    };
    let mut packages = records(result, 1).collect::<Vec<_>>();
    packages.sort_by_key(|p| text(p, 0) != Some("1"));
    let mut output = Vec::new();
    for package in packages {
        for item in records(package, 4).chain(records(package, 5)) {
            let Some(url) = text(item, 3).filter(|s| s.len() <= 1024) else {
                continue;
            };
            for tag in [1, 2] {
                if let Some(key) = text(item, tag).filter(|s| !s.is_empty() && s.len() <= 192) {
                    let key = if tag == 1 {
                        key.trim_matches(['[', ']'])
                    } else {
                        key.trim_end_matches('}')
                    };
                    if tag == 1 || key.starts_with("/{") {
                        output.push((key.into(), url.into()));
                    }
                    if output.len() >= 2048 {
                        return Some(output);
                    }
                }
            }
        }
    }
    Some(output)
}
