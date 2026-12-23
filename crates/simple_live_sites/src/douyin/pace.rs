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
    // 传输块可在编号或长度中间断开。普通记录以换行结束，T 记录按字节数
    // 结束，下一条记录可以紧随其后。不能将正文里的换行解释为记录边界。
    let mut pending = String::new();
    for part in chunks(doc) {
        let Some(part) = part else {
            // 非静态表达式隔断了尚未读完的文本，不能跨过它继续拼接或重找。
            if pending.starts_with(id) && pending[id.len()..].starts_with(":T") {
                return Err(SiteError::Malformed);
            }
            pending.clear();
            continue;
        };
        if pending.is_empty() {
            pending = part;
        } else {
            pending.push_str(&part);
        }
        let mut rest = pending.as_str();
        while !rest.is_empty() {
            let n = rest
                .bytes()
                .take(9)
                .take_while(u8::is_ascii_hexdigit)
                .count();
            if (1..=8).contains(&n)
                && let Some(header) = rest[n..].strip_prefix(":T")
            {
                let Some((len, body)) = header.split_once(',') else {
                    break;
                };
                if !(1..=8).contains(&len.len()) || !len.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err(SiteError::Malformed);
                }
                let size = usize::from_str_radix(len, 16).map_err(|_| SiteError::Malformed)?;
                let selected = &rest[..n] == id;
                if selected && !(1..=MAX_TEXT).contains(&size) {
                    return Err(SiteError::Malformed);
                }
                if body.len() < size {
                    break;
                }
                let (payload, next) = body.split_at_checked(size).ok_or(SiteError::Malformed)?;
                if selected {
                    return Ok(payload.to_owned());
                }
                rest = next;
            } else if let Some((_, next)) = rest.split_once('\n') {
                rest = next;
            } else {
                break;
            }
        }
        pending.drain(..pending.len() - rest.len());
    }
    Err(SiteError::Malformed)
}

#[test]
fn referenced_text_handles_every_split_and_adjacent_byte_counted_records() {
    let frame = |s: &str| {
        format!(
            "self.__pace_f.push([1,{}])",
            serde_json::to_string(s).unwrap()
        )
    };
    let other = "前一条\n1a:T2,[]";
    let expected = r#"{"text":"中文🌅"}"#;
    let wire = format!(
        "3:{{}}\n4:T{:x},{other}1a:T{:x},{expected}5:[]\n",
        other.len(),
        expected.len()
    );
    for (split, _) in wire.char_indices() {
        let doc = frame(&wire[..split]) + &frame(&wire[split..]);
        assert_eq!(text(&doc, "$1a").as_deref(), Ok(expected), "split={split}");
    }
    let doc: String = wire.chars().map(|c| frame(&c.to_string())).collect();
    assert_eq!(text(&doc, "$1a").as_deref(), Ok(expected));
}

#[test]
fn referenced_text_cannot_cross_a_script_expression() {
    let doc = r#"self.__pace_f.push([1,"a:T2,{"])self.__pace_f.push([1,fn()])self.__pace_f.push([1,"}"])"#;
    assert_eq!(text(doc, "$a"), Err(SiteError::Malformed));
}
