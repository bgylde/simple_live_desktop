use crate::{MediaError, Versions, av, check, versions};
use serde::Serialize;
use std::{
    ffi::{CStr, CString, c_char},
    path::{Component, Path, Prefix},
    ptr,
};

#[derive(Debug, Serialize)]
pub struct Probe {
    pub format: String,
    pub duration_us: Option<i64>,
    pub tracks: Vec<Track>,
    pub versions: Versions,
}

#[derive(Debug, Serialize)]
pub struct Track {
    pub index: i32,
    pub codec_type: String,
    pub codec_name: String,
    pub time_base: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub pix_fmt: Option<String>,
    pub sample_rate: Option<i32>,
    pub channels: Option<i32>,
}

fn file_url(path: &Path) -> Result<CString, MediaError> {
    let invalid = || MediaError::new("open", "invalid_input", "仅接受本地磁盘上的普通文件");
    // 在触发系统文件访问之前排除 UNC、设备路径、URL 和 NTFS 备用数据流。
    let local = |path: &Path| {
        path.components().all(|part| match part {
            Component::Prefix(prefix) => {
                matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            }
            Component::Normal(name) => !name.as_encoded_bytes().contains(&b':'),
            _ => true,
        })
    };
    if !local(path) {
        return Err(invalid());
    }
    let resolved = path.canonicalize().map_err(|e| MediaError {
        native_code: e.raw_os_error(),
        ..invalid()
    })?;
    if !local(&resolved) || !resolved.is_file() {
        return Err(invalid());
    }
    let value = resolved.to_str().ok_or_else(invalid)?;
    let value = value.strip_prefix(r"\\?\").unwrap_or(value);
    CString::new(format!("file:{value}")).map_err(|_| invalid())
}

#[derive(Default)]
struct Options(*mut av::AVDictionary);

impl Options {
    fn set(&mut self, key: &CStr, value: &CStr) -> Result<(), MediaError> {
        // SAFETY: 字典由 Options 独占。flags=0 使库复制两个有效的 C 字符串。
        check("open", unsafe {
            av::av_dict_set(&mut self.0, key.as_ptr(), value.as_ptr(), 0)
        })
    }
}

impl Drop for Options {
    fn drop(&mut self) {
        // SAFETY: 只释放库未消费的选项，允许空字典。
        unsafe { av::av_dict_free(&mut self.0) }
    }
}

// 唯一的文件句柄已通过 pb 提供，禁止容器再打开外部文件或网络引用。
pub(crate) extern "C" fn deny_nested(
    _: *mut av::AVFormatContext,
    _: *mut *mut av::AVIOContext,
    _: *const c_char,
    _: i32,
    _: *mut *mut av::AVDictionary,
) -> i32 {
    av::AVERROR_PROTOCOL_NOT_FOUND
}

pub(crate) struct Input {
    pub format: *mut av::AVFormatContext,
    file: *mut av::AVIOContext,
    pub flv_ended: Option<bool>,
    versions: Versions,
}

impl Drop for Input {
    fn drop(&mut self) {
        // SAFETY: 两个指针由此对象独占或为空。CUSTOM_IO 保证解封装器不关闭 file。
        unsafe {
            av::avformat_close_input(&mut self.format);
            av::avio_closep(&mut self.file);
        }
    }
}

impl Input {
    pub(crate) fn empty() -> Result<Self, MediaError> {
        Ok(Self {
            format: ptr::null_mut(),
            file: ptr::null_mut(),
            flv_ended: None,
            versions: versions()?,
        })
    }

    pub fn open(path: &Path) -> Result<Self, MediaError> {
        // SAFETY: 普通本地输入不使用回调。
        unsafe { Self::open_interruptible(path, ptr::null()) }
    }

    /// # Safety
    /// interrupt 为空或指向有效回调。FFmpeg 会复制回调，opaque 在此 Input 释放前必须有效。
    pub(super) unsafe fn open_interruptible(
        path: &Path,
        interrupt: *const av::AVIOInterruptCB,
    ) -> Result<Self, MediaError> {
        let mut input = Self::empty()?;
        let url = file_url(path)?;
        let mut options = Options::default();
        options.set(c"protocol_whitelist", c"file")?;
        // SAFETY: 输出指针初始为空，只读打开固定 file 协议，URL 和字典存活至调用返回。
        check("open", unsafe {
            av::avio_open2(
                &mut input.file,
                url.as_ptr(),
                av::AVIO_FLAG_READ,
                interrupt,
                &mut options.0,
            )
        })?;
        input.flv_ended = input.inspect_flv()?;
        options.set(
            c"format_whitelist",
            c"flv,mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,mpegts",
        )?;
        // SAFETY: 当前线程独占上下文。pb 由 input 持有；失败时 open_input 释放上下文并置空。
        unsafe {
            input.format = av::avformat_alloc_context();
            let ctx = input
                .format
                .as_mut()
                .ok_or_else(|| MediaError::new("open", "allocation", "未能创建解封装器"))?;
            ctx.pb = input.file;
            if let Some(callback) = interrupt.as_ref() {
                ctx.interrupt_callback = *callback;
            }
            ctx.flags |= av::AVFMT_FLAG_CUSTOM_IO;
            ctx.io_open = Some(deny_nested);
            ctx.max_streams = 32;
            ctx.probesize = 4 * 1024 * 1024;
            ctx.max_analyze_duration = 5_000_000;
            ctx.error_recognition |= av::AV_EF_EXPLODE;
            check(
                "open",
                av::avformat_open_input(
                    &mut input.format,
                    c"local".as_ptr(),
                    ptr::null(),
                    &mut options.0,
                ),
            )?;
            check(
                "probe",
                av::avformat_find_stream_info(input.format, ptr::null_mut()),
            )?;
        }
        Ok(input)
    }

    fn read_at<const N: usize>(&mut self, offset: i64) -> Result<[u8; N], MediaError> {
        let mut data = [0; N];
        // SAFETY: file 只由本线程访问，目标数组恰有 N 个可写字节，调用处 N 至多 13。
        unsafe {
            if av::avio_seek(self.file, offset, 0) != offset
                || av::avio_read(self.file, data.as_mut_ptr(), N as i32) != N as i32
            {
                return Err(truncated());
            }
        }
        Ok(data)
    }

    fn inspect_flv(&mut self) -> Result<Option<bool>, MediaError> {
        let header = self.read_at::<13>(0)?;
        let mut ended = None;
        if &header[..3] == b"FLV" {
            // FFmpeg 可将不完整的末尾标签视为 EOF。核对末尾 PreviousTagSize 及对应标签头。
            // SAFETY: 此处只借用打开成功、可定位的本地 AVIO，尚未交给解封装器。
            let length = unsafe { av::avio_size(self.file) };
            if length < 28 {
                return Err(truncated());
            }
            let tag_size = u32::from_be_bytes(self.read_at(length - 4)?);
            let start = length - 4 - i64::from(tag_size);
            let data_offset = u32::from_be_bytes([header[5], header[6], header[7], header[8]]);
            if data_offset < 9 || start < i64::from(data_offset) + 4 || tag_size < 13 {
                return Err(truncated());
            }
            let tag = self.read_at::<13>(start)?;
            ended = Some(validate_last_tag(tag_size, &tag)?);
        }
        // SAFETY: 将同一个有效 AVIO 重置到文件开头，之后才允许 FFmpeg 探测内容。
        if unsafe { av::avio_seek(self.file, 0, 0) } != 0 {
            return Err(truncated());
        }
        Ok(ended)
    }

    pub fn stream(&self, index: usize) -> Result<&av::AVStream, MediaError> {
        // SAFETY: 已成功探测的 format 在本次借用期内不读包，streams 有 nb_streams 个条目。
        unsafe {
            let format = &*self.format;
            if index < format.nb_streams as usize
                && let Some(stream) = (*format.streams.add(index)).as_ref()
                && !stream.codecpar.is_null()
            {
                return Ok(stream);
            }
        }
        Err(MediaError::new("probe", "missing_stream", "找不到有效轨道"))
    }

    pub fn read_error(&self) -> Result<(), MediaError> {
        // SAFETY: 自有 file 一直存活到解封装器关闭。
        check("read", unsafe { (*self.file).error })
    }

    pub fn select(&self, audio: bool) -> Result<TrackInfo, MediaError> {
        let (kind, stage, missing, description) = if audio {
            (
                av::AVMediaType::AVMEDIA_TYPE_AUDIO,
                "audio",
                "no_audio",
                "输入没有音轨",
            )
        } else {
            (
                av::AVMediaType::AVMEDIA_TYPE_VIDEO,
                "decode",
                "no_video",
                "输入没有视频轨道",
            )
        };
        // SAFETY: 探测结束且未并发读包，仅在输入线程查找轨道。
        let index =
            unsafe { av::av_find_best_stream(self.format, kind, -1, -1, ptr::null_mut(), 0) };
        if index == av::AVERROR_STREAM_NOT_FOUND {
            return Err(MediaError {
                native_code: Some(index),
                ..MediaError::new(stage, missing, description)
            });
        }
        check(stage, index)?;
        let stream = self.stream(index as usize)?;
        // SAFETY: stream() 检查了 codecpar，输入上下文在复制完成前独占存活。
        let source = unsafe { &*stream.codecpar };
        let params = Parameters::copy(source)?;
        Ok(TrackInfo {
            params,
            index,
            time_base: stream.time_base,
            start_time: stream.start_time,
            avg_frame_rate: stream.avg_frame_rate,
            r_frame_rate: stream.r_frame_rate,
            sample_aspect_ratio: stream.sample_aspect_ratio,
            // Enhanced FLV 的 HEVC 不要求 AVC sequence end，正常文件也可能以 AAC 标签结尾。
            // 所有本地 FLV 仍须通过 inspect_flv 的末标签长度、位置和 PreviousTagSize 检查。
            partial: source.codec_id == av::AVCodecID::AV_CODEC_ID_H264
                && self.flv_ended == Some(false),
        })
    }
}

struct Parameters(*mut av::AVCodecParameters);

// SAFETY: 仅移动深拷贝的纯数据和 FFmpeg 私有分配，不持有任何 AVStream 或设备引用。
// 同一份参数不在线程间共享可变访问，持有者独占释放权。
unsafe impl Send for Parameters {}

impl Parameters {
    fn copy(source: &av::AVCodecParameters) -> Result<Self, MediaError> {
        // SAFETY: 新参数对象由 Parameters 独占，复制失败也会释放已分配的字段。
        unsafe {
            let copy = Self(av::avcodec_parameters_alloc());
            if copy.0.is_null() {
                return Err(MediaError::new("probe", "allocation", "无法分配轨道参数"));
            }
            check("probe", av::avcodec_parameters_copy(copy.0, source))?;
            Ok(copy)
        }
    }
}

impl Drop for Parameters {
    fn drop(&mut self) {
        // SAFETY: 仅释放该对象独占的副本或空指针。
        unsafe { av::avcodec_parameters_free(&mut self.0) };
    }
}

/// 探测得到的独立参数快照，解码端不访问解封装器。
pub(crate) struct TrackInfo {
    params: Parameters,
    pub index: i32,
    pub time_base: av::AVRational,
    pub start_time: i64,
    pub avg_frame_rate: av::AVRational,
    pub r_frame_rate: av::AVRational,
    pub sample_aspect_ratio: av::AVRational,
    pub partial: bool,
}

impl TrackInfo {
    pub fn params(&self) -> &av::AVCodecParameters {
        // SAFETY: Parameters 成功构造时非空，借用不会超过快照生存期。
        unsafe { &*self.params.0 }
    }

    pub fn duplicate(&self) -> Result<Self, MediaError> {
        Ok(Self {
            params: Parameters::copy(self.params())?,
            ..*self
        })
    }
}

fn truncated() -> MediaError {
    MediaError::new("open", "truncated", "文件不完整或末尾标签损坏")
}

fn validate_last_tag(size: u32, tag: &[u8; 13]) -> Result<bool, MediaError> {
    let payload = u32::from_be_bytes([0, tag[1], tag[2], tag[3]]);
    if !matches!(tag[0], 8 | 9 | 18) || payload + 11 != size || tag[8..11] != [0, 0, 0] {
        return Err(truncated());
    }
    Ok(tag[0] == 9 && tag[11] & 0xf == 7 && tag[12] == 2)
}

unsafe fn name(raw: *const c_char) -> String {
    if raw.is_null() {
        return "unknown".into();
    }
    // SAFETY: 调用点只传入 FFmpeg 自带的以 NUL 结尾的静态名称，立刻复制。
    unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned()
}

fn pixel_name(id: i32) -> Option<String> {
    // SAFETY: 枚举只读的库内描述符，避免将未经验证的整数强转成 Rust 枚举。
    unsafe {
        let mut desc = av::av_pix_fmt_desc_next(ptr::null());
        while !desc.is_null() {
            if av::av_pix_fmt_desc_get_id(desc) as i32 == id {
                return Some(name((*desc).name));
            }
            desc = av::av_pix_fmt_desc_next(desc);
        }
    }
    None
}

pub fn probe(path: &Path) -> Result<Probe, MediaError> {
    let input = Input::open(path)?;
    // SAFETY: input 在整个探测过程中保持只读，持有 format、流数组与每条流的 codecpar。
    unsafe {
        let format = &*input.format;
        let mut tracks = Vec::new();
        for index in 0..format.nb_streams as usize {
            let stream = input.stream(index)?;
            let p = &*stream.codecpar;
            let video = p.codec_type == av::AVMediaType::AVMEDIA_TYPE_VIDEO;
            let audio = p.codec_type == av::AVMediaType::AVMEDIA_TYPE_AUDIO;
            tracks.push(Track {
                index: stream.index,
                codec_type: name(av::av_get_media_type_string(p.codec_type)),
                codec_name: name(av::avcodec_get_name(p.codec_id)),
                time_base: format!("{}/{}", stream.time_base.num, stream.time_base.den),
                width: (video && p.width > 0).then_some(p.width),
                height: (video && p.height > 0).then_some(p.height),
                pix_fmt: if video { pixel_name(p.format) } else { None },
                sample_rate: (audio && p.sample_rate > 0).then_some(p.sample_rate),
                channels: (audio && p.ch_layout.nb_channels > 0).then_some(p.ch_layout.nb_channels),
            });
        }
        Ok(Probe {
            format: name((*format.iformat).name),
            duration_us: (format.duration != av::AV_NOPTS_VALUE).then_some(format.duration),
            tracks,
            versions: input.versions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_files_only() {
        for input in [
            "https://invalid.test/movie",
            "concat:a|b",
            r"\\host\share\clip",
            r"C:\video:stream",
        ] {
            let error = file_url(Path::new(input)).unwrap_err();
            assert_eq!(error.exit_code(), 3);
            assert!(!error.to_string().contains(input));
        }
    }

    #[test]
    fn detect_partial_flv_tag_and_absent_sequence_end() {
        let mut tag = [0; 13];
        tag[0] = 9;
        tag[3] = 5;
        tag[11] = 0x17;
        tag[12] = 2;
        assert!(validate_last_tag(16, &tag).unwrap());
        assert_eq!(validate_last_tag(17, &tag).unwrap_err().kind, "truncated");
        tag[12] = 1;
        assert!(!validate_last_tag(16, &tag).unwrap());
    }
}
