//! 只解码公开页面的静态字符串和按 UTF-8 字节计长的文本块，不执行脚本。
use crate::{SiteError, SiteResult};

const MAX_TEXT: usize = 512 * 1024;

/// 页面总大小已由 http 层限制为 2 MiB。区分字符串参数和不能读取的表达式，
/// 避免把两个不相邻的静态块拼在一起。
fn chunks(doc: &str) -> impl Iterator<Item = Option<String>> + '_ {
    doc.split("self.__pace_f.push([1,")
        .skip(1)
        .take(128)
        .map(|frame| {
            let frame = frame.trim_start();
            let mut json = serde_json::Deserializer::from_str(frame).into_iter::<String>();
            let value = json.next()?.ok()?;
            frame[json.byte_offset()..]
                .trim_start()
                .strip_prefix(']')?
                .trim_start()
                .strip_prefix(')')?;
            Some(value)
        })
}

#[cfg(test)]
pub(super) fn frames(doc: &str) -> impl Iterator<Item = String> + '_ {
    chunks(doc).flatten()
}

/// 目录 JSON 在传输块边界处可以尚未结束，甚至字段名也可能被截断。
/// 仅拼至下一次记录结束，已完整的块直接交给调用方，不复制整页。
pub(super) fn records(doc: &str) -> impl Iterator<Item = String> + '_ {
    let mut parts = chunks(doc);
    std::iter::from_fn(move || {
        let mut record = parts.by_ref().flatten().next()?;
        while !record.ends_with('\n') {
            let Some(Some(next)) = parts.next() else {
                break;
            };
            record.push_str(&next);
        }
        Some(record)
    })
}

/// 页面将较长的 stream_data 保存成 "$1a" 等文本引用，前置头形如 "1a:T3c2,"。
/// 只接受对应的 T 类型记录，既不跟随外部地址也不递归解引用。
pub(super) fn text(doc: &str, reference: &str) -> SiteResult<String> {
    let id = reference
        .strip_prefix('$')
        .filter(|s| (1..=8).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or(SiteError::Malformed)?;
    let prefix = format!("{id}:T");
    let mut parts = chunks(doc);
    while let Some(part) = parts.next() {
        let Some(part) = part else { continue };
        let mut start = 0;
        for line in part.split_inclusive('\n') {
            if let Some(tail) = line.strip_prefix(&prefix) {
                let (len, _) = tail.split_once(',').ok_or(SiteError::Malformed)?;
                if !(1..=8).contains(&len.len()) || !len.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err(SiteError::Malformed);
                }
                let size = usize::from_str_radix(len, 16).map_err(|_| SiteError::Malformed)?;
                if !(1..=MAX_TEXT).contains(&size) {
                    return Err(SiteError::Malformed);
                }
                let mut payload = String::with_capacity(size);
                let offset = start + prefix.len() + len.len() + 1;
                let mut chunk = &part[offset..];
                let mut next;
                loop {
                    let need = size - payload.len();
                    if chunk.len() >= need {
                        payload.push_str(chunk.get(..need).ok_or(SiteError::Malformed)?);
                        return Ok(payload);
                    }
                    payload.push_str(chunk);
                    next = parts.next().flatten().ok_or(SiteError::Malformed)?;
                    chunk = &next;
                }
            }
            start += line.len();
        }
    }
    Err(SiteError::Malformed)
}

#[test]
fn referenced_text_cannot_cross_a_script_expression() {
    let doc = r#"self.__pace_f.push([1,"a:T2,{"])self.__pace_f.push([1,fn()])self.__pace_f.push([1,"}"])"#;
    assert_eq!(text(doc, "$a"), Err(SiteError::Malformed));
}
