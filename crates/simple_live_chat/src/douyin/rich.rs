use super::{Error, Fields, Value, bytes, text};
use crate::Emotes;

fn string(data: &[u8], tag: u32) -> Option<&str> {
    std::str::from_utf8(bytes(data, tag).ok()?)
        .ok()
        .filter(|s| !s.is_empty())
}

// 优先匹配完整的方括号标记；无标签的图片仅可使用当前游标处的标记。
fn image_token(text: &str, label: Option<&str>) -> Option<std::ops::Range<usize>> {
    if let Some(label) = label {
        if label.len() > text.len() {
            return None;
        }
        if !label.starts_with('[') {
            let token = format!("[{label}]");
            if let Some(start) = text.find(&token) {
                return Some(start..start + token.len());
            }
        }
        let start = text.find(label)?;
        return Some(start..start + label.len());
    }
    let close = text.strip_prefix('[')?.find(']')?;
    (close > 0 && !text[1..=close].contains('[')).then_some(0..close + 2)
}

// ChatMessage.rtfContent -> Text.piecesList。只接受图片字段，正文中的网址始终按字面显示。
fn pieces(data: &[u8], plain: Option<&str>) -> Option<(String, Emotes)> {
    let mut fields = Fields(data);
    let mut output = String::new();
    let mut cursor = 0;
    let mut emotes = Emotes::default();
    let mut count = 0;
    while let Some((tag, value)) = fields.next().ok()? {
        let (4, Value::Bytes(piece)) = (tag, value) else {
            continue;
        };
        count += 1;
        if count > 128 {
            return None;
        }
        let image = bytes(piece, 8).and_then(|data| bytes(data, 1)).ok();
        let pattern = bytes(piece, 7).ok().and_then(|v| string(v, 2));
        let label = image
            .and_then(|img| bytes(img, 8).ok())
            .and_then(|v| string(v, 4).or_else(|| string(v, 1)))
            .or_else(|| string(piece, 3))
            .or(pattern);
        // 字段 22 可能只包含若干图片。字段 3 存在时始终保留它作为正文和过滤依据，
        // 按顺序定位已知标签；缺失或不匹配的片段不占用其他正文的位置。
        let range = if let Some(text) = plain {
            let remaining = &text[cursor..];
            if image.is_none() {
                if let Some(label) = label
                    && let Some(offset) = remaining.find(label)
                {
                    cursor += offset + label.len();
                }
                continue;
            }
            let Some(token) = image_token(remaining, label) else {
                continue;
            };
            let start = cursor + token.start;
            cursor += token.end;
            start..cursor
        } else {
            let fallback = if image.is_some() {
                label.unwrap_or("[表情]")
            } else {
                label?
            };
            if output.len() + fallback.len() > 1024 || fallback.chars().any(char::is_control) {
                return None;
            }
            let start = output.len();
            output.push_str(fallback);
            start..output.len()
        };
        if let Some(img) = image {
            let mut urls = Fields(img);
            while let Some((tag, value)) = urls.next().ok()? {
                if let (1 | 2 | 7, Value::Bytes(raw)) = (tag, value)
                    && let Ok(url) = std::str::from_utf8(raw)
                    && emotes.douyin_image(range.clone(), url)
                {
                    break;
                }
            }
        }
    }
    if let Some(text) = plain {
        return Some((text.to_owned(), emotes));
    }
    if output.is_empty() {
        output = string(data, 2)?.to_owned();
    }
    if crate::protocol::clean(&output, 256)? != output {
        return None;
    }
    Some((output, emotes))
}

pub(super) fn content(data: &[u8]) -> Result<(String, Emotes), Error> {
    let plain = text(data, 3, 256);
    if let Ok(rtf) = bytes(data, 22)
        && rtf.len() <= 64 * 1024
        && let Some(result) = pieces(rtf, plain.as_deref().ok())
    {
        return Ok(result);
    }
    Ok((plain?, Emotes::default()))
}
