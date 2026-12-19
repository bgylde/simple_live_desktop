//! 只读 UWP LocalState 所需的 REGF 子集。所有偏移均相对首个 hbin。
//! 不加载系统注册表、不修复文件、不读日志、不遍历其他容器。
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fs::File, io::Read, path::Path};

const PAGE: usize = 4096;
const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const INVALID: &str = "设置快照不完整或格式不支持";
const UWP: u32 = 100_000_000;

fn bytes<const N: usize>(data: &[u8], pos: usize) -> Result<[u8; N]> {
    data.get(pos..pos.checked_add(N).context(INVALID)?)
        .and_then(|s| s.try_into().ok())
        .context(INVALID)
}
fn word(data: &[u8], pos: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(bytes(data, pos)?))
}
fn dword(data: &[u8], pos: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes(data, pos)?))
}
fn utf16(data: &[u8]) -> Result<String> {
    let (pairs, tail) = data.as_chunks::<2>();
    ensure!(tail.is_empty(), INVALID);
    let units: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    String::from_utf16(&units).map_err(|_| anyhow::anyhow!(INVALID))
}
fn name(cell: &[u8], start: usize, len: u16, ascii: bool) -> Result<String> {
    let raw = cell.get(start..start + usize::from(len)).context(INVALID)?;
    ensure!(raw.len() <= 512, INVALID);
    if ascii {
        return Ok(if raw.is_ascii() {
            String::from_utf8_lossy(raw).into_owned()
        } else {
            String::new()
        });
    }
    utf16(raw)
}

struct Hive<'a> {
    data: &'a [u8],
    allocated: Vec<bool>,
    root: u32,
}

impl<'a> Hive<'a> {
    fn parse(input: &'a [u8]) -> Result<Self> {
        ensure!(
            input.starts_with(b"regf")
                && dword(input, 4)? == dword(input, 8)?
                && dword(input, 20)? == 1
                && (3..=6).contains(&dword(input, 24)?)
                && dword(input, 28)? == 0
                && dword(input, 32)? == 1,
            INVALID
        );
        let mut checksum = 0;
        for p in (0..508).step_by(4) {
            checksum ^= dword(input, p)?;
        }
        ensure!(
            dword(input, 508)? == checksum.clamp(1, u32::MAX - 1),
            INVALID
        );
        let size = dword(input, 40)? as usize;
        let data = input
            .get(PAGE..)
            .and_then(|v| v.get(..size))
            .context(INVALID)?;
        // 只允许引用确切的已分配单元起点。拒绝指向空闲记录或任意值内部的偏移。
        let mut allocated = vec![false; size / 8];
        let mut bin = 0;
        while bin < size {
            ensure!(
                &bytes::<4>(data, bin)? == b"hbin" && dword(data, bin + 4)? as usize == bin,
                INVALID
            );
            let length = dword(data, bin + 8)? as usize;
            ensure!(
                length >= PAGE && length.is_multiple_of(PAGE) && length <= size - bin,
                INVALID
            );
            let mut offset = bin + 32;
            bin += length;
            while offset < bin {
                let n = i32::from_le_bytes(bytes(data, offset)?);
                let span = n.unsigned_abs() as usize;
                ensure!(
                    span >= 8 && span.is_multiple_of(8) && span <= bin - offset,
                    INVALID
                );
                allocated[offset / 8] = n < 0;
                offset += span;
            }
        }
        Ok(Self {
            data,
            allocated,
            root: dword(input, 36)?,
        })
    }

    fn cell(&self, address: u32) -> Result<&'a [u8]> {
        let pos = address as usize;
        ensure!(
            pos.is_multiple_of(8) && self.allocated.get(pos / 8) == Some(&true),
            INVALID
        );
        let len = i32::from_le_bytes(bytes(self.data, pos)?).unsigned_abs() as usize;
        self.data.get(pos + 4..pos + len).context(INVALID)
    }

    fn children(&self, address: u32, direct: bool, out: &mut Vec<u32>) -> Result<()> {
        let list = self.cell(address)?;
        let count = usize::from(word(list, 2)?);
        ensure!(count <= MAX_ENTRIES, INVALID);
        let signature = bytes::<2>(list, 0)?;
        let stride = match &signature {
            b"li" => 4,
            b"lf" | b"lh" => 8,
            b"ri" if !direct => 4,
            _ => anyhow::bail!(INVALID),
        };
        for i in 0..count {
            let key = dword(list, 4 + i * stride)?;
            if &signature == b"ri" {
                self.children(key, true, out)?;
            } else {
                ensure!(out.len() < MAX_ENTRIES, INVALID);
                out.push(key);
            }
        }
        Ok(())
    }

    fn local(&self) -> Result<&'a [u8]> {
        let root = self.cell(self.root)?;
        ensure!(root.starts_with(b"nk"), INVALID);
        let mut keys = Vec::new();
        self.children(dword(root, 28)?, false, &mut keys)?;
        ensure!(keys.len() == dword(root, 20)? as usize, INVALID);
        let mut local = None;
        for key in keys {
            let nk = self.cell(key)?;
            ensure!(
                nk.starts_with(b"nk") && dword(nk, 16)? == self.root,
                INVALID
            );
            let label = name(nk, 76, word(nk, 72)?, word(nk, 2)? & 32 != 0)?;
            if label.eq_ignore_ascii_case("LocalState") {
                ensure!(local.replace(nk).is_none(), INVALID);
            }
        }
        local.context("未找到 UWP 本地设置")
    }

    fn values(&self) -> Result<BTreeMap<&'static str, String>> {
        let key = self.local()?;
        let count = dword(key, 36)? as usize;
        ensure!((1..=MAX_ENTRIES).contains(&count), INVALID);
        let table = self.cell(dword(key, 40)?)?;
        let mut fields = BTreeMap::new();
        for i in 0..count {
            let vk = self.cell(dword(table, 4 * i)?)?;
            ensure!(vk.starts_with(b"vk"), INVALID);
            let key = name(vk, 20, word(vk, 2)?, word(vk, 16)? & 1 != 0)?;
            // 未在白名单内的项连数据指针也不跟随，避免解析、复制或输出账号信息。
            let Some(&known) = super::KEYS.iter().find(|s| key.eq_ignore_ascii_case(s)) else {
                continue;
            };
            let length = dword(vk, 4)? as usize;
            ensure!((8..=16384).contains(&length), INVALID);
            let data = self.cell(dword(vk, 8)?)?.get(..length).context(INVALID)?;
            let value = decode(dword(vk, 12)?, &data[..length - 8])?;
            ensure!(fields.insert(known, value).is_none(), INVALID);
        }
        ensure!(!fields.is_empty(), "快照没有可迁移的 AllLive 设置");
        Ok(fields)
    }
}

// UWP 值末尾有 8 字节时间戳。支持工具包序列化文本及对应的原生标量。
fn decode(kind: u32, v: &[u8]) -> Result<String> {
    Ok(match kind.checked_sub(UWP) {
        Some(4) if v.len() == 4 => i32::from_le_bytes(bytes(v, 0)?).to_string(),
        Some(9) if v.len() == 8 => f64::from_le_bytes(bytes(v, 0)?).to_string(),
        Some(11) if v == [0] || v == [1] => (v[0] == 1).to_string(),
        Some(12) => {
            let text = utf16(v.strip_suffix(&[0, 0]).unwrap_or(v))?;
            ensure!(!text.contains('\0'), INVALID);
            text
        }
        _ => anyhow::bail!(INVALID),
    })
}

pub(super) fn read(path: &Path) -> Result<BTreeMap<&'static str, String>> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    let file = options
        .open(path)
        .map_err(|_| anyhow::anyhow!("请先关闭 UWP 并选择可读的设置快照"))?;
    let info = file.metadata()?;
    ensure!(
        info.is_file() && (8192..=MAX_FILE).contains(&info.len()),
        INVALID
    );
    let mut data = Vec::with_capacity(info.len() as usize);
    file.take(MAX_FILE + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == info.len(), INVALID);
    Hive::parse(&data)?.values()
}
