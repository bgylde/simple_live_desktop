//! 只读自定义 AVIO。FFmpeg 只看见媒体字节和匿名输入名，永远不接触 URL 和请求头。
use super::{MediaError, Packet, Shared, network, queue::MAX_BYTES};
use crate::{
    av,
    input::{Input, deny_nested},
};
use player_net::{Container, LiveStream, NetError, Stream};
use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const OPEN: Duration = Duration::from_secs(8);
const IDLE: Duration = Duration::from_secs(5);
const BUFFER: usize = 32 * 1024;

fn external(e: NetError) -> MediaError {
    MediaError {
        native_code: e.code(),
        ..network(
            e.kind(),
            e.redirect_reason().unwrap_or("直播连接或读取失败"),
        )
    }
}

impl MediaError {
    /// 可用于指标的封闭分类。保持 kind 不变以沿用 invalid_input 的备线与重试策略。
    pub fn redirect_reason(&self) -> Option<&'static str> {
        match (self.stage, self.kind, self.description) {
            (
                "network",
                "invalid_input",
                reason @ ("redirect_format" | "redirect_protocol" | "redirect_origin"
                | "redirect_domain" | "redirect_port" | "redirect_path"
                | "redirect_limit"),
            ) => Some(reason),
            _ => None,
        }
    }
}

/// AVIOInterruptCB 只读取单调时钟和原子变量。读回调向网络层传递同一截止时刻。
struct Interrupt {
    shared: Arc<Shared>,
    start: Instant,
    deadline_us: AtomicU64,
}

impl Interrupt {
    fn deadline(&self) -> Instant {
        self.start + Duration::from_micros(self.deadline_us.load(Ordering::Acquire))
    }

    fn arm(&self, next: Instant) {
        let us = next.saturating_duration_since(self.start).as_micros() as u64;
        self.deadline_us.store(us, Ordering::Release);
    }

    fn expired(&self) -> bool {
        self.start.elapsed().as_micros() >= u128::from(self.deadline_us.load(Ordering::Acquire))
    }
}

unsafe extern "C" fn interrupt(opaque: *mut c_void) -> i32 {
    // SAFETY: opaque 指向 Reader 持有的稳定堆对象，关闭 AVFormatContext 之后才释放。
    let clock = unsafe { &*opaque.cast::<Interrupt>() };
    i32::from(clock.shared.stopped(false) || clock.expired())
}

/// 跨 HTTP 分块核对 FLV 文件头和每个标签长度，在 FFmpeg 按声明长度分配前拒绝超大包。
#[derive(Default)]
struct Flv {
    bytes: [u8; 11],
    used: usize,
    skip: usize,
    header: bool,
}

impl Flv {
    fn check(&mut self, mut data: &[u8]) -> Result<(), MediaError> {
        while !data.is_empty() {
            if self.skip > 0 {
                let len = self.skip.min(data.len());
                self.skip -= len;
                data = &data[len..];
                continue;
            }
            let need = if self.header { 11 } else { 9 };
            let len = (need - self.used).min(data.len());
            self.bytes[self.used..self.used + len].copy_from_slice(&data[..len]);
            data = &data[len..];
            self.used += len;
            if self.used < need {
                break;
            }
            self.used = 0;
            let b = &self.bytes;
            if !self.header {
                let offset = u32::from_be_bytes([b[5], b[6], b[7], b[8]]);
                if &b[..4] != b"FLV\x01" || !(9..=4096).contains(&offset) {
                    return Err(network("invalid_input", "无效的直播 FLV 头"));
                }
                self.header = true;
                self.skip = offset as usize - 9 + 4;
            } else {
                let size = u32::from_be_bytes([0, b[1], b[2], b[3]]) as usize;
                if size > MAX_BYTES {
                    return Err(network("packet_too_large", "直播 FLV 标签超过限制"));
                }
                if !matches!(b[0], 8 | 9 | 18) {
                    return Err(network("invalid_input", "不支持的直播 FLV 标签"));
                }
                self.skip = size + 4;
            }
        }
        Ok(())
    }
}

struct Reader {
    stream: Stream,
    clock: Box<Interrupt>,
    buffer: Vec<u8>,
    idle_deadline: Instant,
    opening: bool,
    failed: Option<MediaError>,
    flv: Option<Flv>,
}

impl Reader {
    fn read(&mut self, limit: usize) -> Result<usize, MediaError> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        if self.clock.shared.stopped(false) {
            return Err(network("cancelled", "已取消直播读取"));
        }
        let count = self
            .stream
            .read_until(&mut self.buffer[..limit.min(BUFFER)], self.clock.deadline())
            .map_err(external)?;
        if count == 0 {
            return Err(network("eof", "直播 HTTP 响应体已结束"));
        }
        self.clock
            .shared
            .received
            .fetch_add(count as u64, Ordering::Relaxed);
        self.idle_deadline = Instant::now() + self.stream.idle_timeout();
        self.clock.arm(if self.opening {
            self.idle_deadline.min(self.clock.start + OPEN)
        } else {
            self.idle_deadline
        });
        if let Some(flv) = &mut self.flv {
            flv.check(&self.buffer[..count])?;
        }
        Ok(count)
    }
}

unsafe extern "C" fn read(opaque: *mut c_void, dst: *mut u8, size: i32) -> i32 {
    if size <= 0 || dst.is_null() || opaque.is_null() {
        return av::AVERROR_EXIT;
    }
    // SAFETY: AVIO 同步调用本函数。仅输入线程可访问独占 Reader，回调数据晚于 AVIO 释放。
    let reader = unsafe { &mut *opaque.cast::<Reader>() };
    let result = catch_unwind(AssertUnwindSafe(|| reader.read(size as usize)));
    match result.unwrap_or_else(|_| Err(network("network", "直播读取异常"))) {
        Ok(count) => {
            // SAFETY: FFmpeg 提供 size 个可写字节，目标可能未初始化。源为已填充的独立缓冲区。
            unsafe { ptr::copy_nonoverlapping(reader.buffer.as_ptr(), dst, count) };
            count as i32
        }
        Err(error) => {
            reader.failed = Some(error);
            if error.kind == "eof" {
                av::AVERROR_EOF
            } else {
                av::AVERROR_EXIT
            }
        }
    }
}

struct Avio {
    ctx: *mut av::AVIOContext,
    reader: *mut Reader,
}

impl Avio {
    fn new(reader: Box<Reader>) -> Result<Self, MediaError> {
        let allocation = || MediaError::new("open", "allocation", "无法分配直播 AVIO");
        // SAFETY: 库要求 av_malloc 分配的缓冲区。Reader 从此由 Avio 独占，
        // 直到上下文关闭后才重建 Box。分配失败时在本函数内部回收两者。
        unsafe {
            let buffer = av::av_malloc(BUFFER).cast::<u8>();
            if buffer.is_null() {
                return Err(allocation());
            }
            let reader = Box::into_raw(reader);
            let ctx = av::avio_alloc_context(
                buffer,
                BUFFER as i32,
                0,
                reader.cast(),
                Some(read),
                None,
                None,
            );
            if ctx.is_null() {
                av::av_free(buffer.cast());
                drop(Box::from_raw(reader));
                return Err(allocation());
            }
            (*ctx).seekable = 0;
            Ok(Self { ctx, reader })
        }
    }

    fn reader(&self) -> &Reader {
        // SAFETY: 仅在输入线程上两次 FFmpeg 调用之间短暂借用，此时没有在途回调。
        unsafe { &*self.reader }
    }
}

impl Drop for Avio {
    fn drop(&mut self) {
        // SAFETY: 解封装器已关闭。库可能替换最初的 buffer，因此释放当前指针再销毁自定义 AVIO。
        // 两种回调均不再可能调用，最后归还唯一的 Reader 和连接。
        unsafe {
            av::av_freep(ptr::addr_of_mut!((*self.ctx).buffer).cast());
            av::avio_context_free(&mut self.ctx);
            drop(Box::from_raw(self.reader));
        }
    }
}

/// 按字段声明顺序依次关闭 AVFormatContext、自定义 AVIO，最后释放回调状态与连接。
pub(super) struct Network {
    pub input: Input,
    avio: Avio,
}

impl Network {
    pub fn open(source: &LiveStream, shared: Arc<Shared>) -> Result<Self, MediaError> {
        let input = Input::empty()?;
        let start = Instant::now();
        let deadline = start + OPEN;
        let stream = Stream::open_until(source, shared.stop.clone(), deadline).map_err(external)?;
        let container = stream.container();
        let _ = shared.container.set(match container {
            Container::Flv => "flv",
            Container::MpegTs => "mpegts",
            Container::FragmentedMp4 => "fmp4",
        });
        let (demuxer, filename) = match container {
            Container::Flv => (c"flv", c"live.flv"),
            Container::MpegTs => (c"mpegts", c"live.ts"),
            Container::FragmentedMp4 => (c"mov", c"live.mp4"),
        };
        let clock = Box::new(Interrupt {
            shared,
            start,
            deadline_us: AtomicU64::new(0),
        });
        let idle_deadline = Instant::now() + IDLE;
        clock.arm(deadline.min(idle_deadline));
        let reader = Box::new(Reader {
            stream,
            clock,
            buffer: vec![0; BUFFER],
            idle_deadline,
            opening: true,
            failed: None,
            flv: (container == Container::Flv).then(Flv::default),
        });
        let avio = Avio::new(reader)?;
        let mut io = Self { input, avio };
        // SAFETY: 独占 AVFormatContext。设置外部只读 pb、协议限制与中断指针后才允许打开。
        // 指定的解封装器由库静态持有。open_input 失败会清空输入上下文，pb 仍由 Avio 管理。
        unsafe {
            let format = av::av_find_input_format(demuxer.as_ptr());
            if format.is_null() {
                return Err(network("invalid_input", "FFmpeg 缺少对应直播解封装器"));
            }
            io.input.format = av::avformat_alloc_context();
            let ctx = io
                .input
                .format
                .as_mut()
                .ok_or_else(|| MediaError::new("open", "allocation", "无法分配直播输入"))?;
            ctx.pb = io.avio.ctx;
            ctx.flags |= av::AVFMT_FLAG_CUSTOM_IO;
            ctx.io_open = Some(deny_nested);
            ctx.interrupt_callback = av::AVIOInterruptCB {
                callback: Some(interrupt),
                opaque: ptr::from_ref(io.avio.reader().clock.as_ref())
                    .cast_mut()
                    .cast(),
            };
            ctx.max_streams = 8;
            // mpegts_read_header 会按 probesize / 188 预读 TS 包。直播每片都带 PAT/PMT，
            // 只为节目表保留 64 包，随后为实际解码参数探测恢复原有预算。
            const PROBE: i64 = 768 * 1024;
            ctx.probesize = if container == Container::MpegTs {
                188 * 64
            } else {
                PROBE
            };
            // 非独立 TS 分片可能在下个随机访问点才携带 SPS/PPS。参数齐全时
            // FFmpeg 仍会提前结束。只提高该容器的媒体时长上限，字节与连接期限不变。
            ctx.max_analyze_duration = if container == Container::MpegTs {
                2_000_000
            } else {
                300_000
            };
            ctx.fps_probe_size = 10;
            // TS 中标记为 AAC 的 PES 仍会触发 FFmpeg 二次识别，识别前所有轨道一起排队。
            // 完整 AAC 参数靠后续流探测，限制二次识别包数，保留高码率视频的字节预算。
            ctx.max_probe_packets = if container == Container::MpegTs {
                4
            } else {
                48
            };
            ctx.error_recognition |= av::AV_EF_EXPLODE;
            let opened = av::avformat_open_input(
                &mut io.input.format,
                filename.as_ptr(),
                format,
                ptr::null_mut(),
            );
            io.check("open", opened)?;
            if container == Container::MpegTs {
                (*io.input.format).probesize = PROBE;
            }
            let probed = av::avformat_find_stream_info(io.input.format, ptr::null_mut());
            io.check("probe", probed)?;
            // 已确认连接和探测均在总共 8 秒内完成。读取期限从最后一个媒体数据块算起。
            (*io.avio.reader).opening = false;
        }
        let reader = io.avio.reader();
        reader.clock.arm(reader.idle_deadline);
        Ok(io)
    }

    pub fn read(&mut self, packet: &Packet) -> Result<(), MediaError> {
        // SAFETY: 仅输入线程操作上下文，传入独占、已清空的包头。
        let result = unsafe { av::av_read_frame(self.input.format, packet.0) };
        self.check("read", result)
    }

    fn check(&self, stage: &'static str, result: i32) -> Result<(), MediaError> {
        let reader = self.avio.reader();
        Self::check_result(stage, result, reader.failed, reader.clock.expired())
            .inspect_err(|e| reader.clock.shared.failure_at(stage, e))
    }

    fn check_result(
        stage: &'static str,
        result: i32,
        failed: Option<MediaError>,
        expired: bool,
    ) -> Result<(), MediaError> {
        // HTTP 已结束时，FFmpeg 仍可能返回缓存的有效包。等解封装停止后再上报原始来源。
        if let Some(error) = failed
            && (result < 0 || error.kind != "eof")
        {
            return Err(error);
        }
        if expired {
            return Err(network("timeout", "直播打开或读取超时"));
        }
        // 未观察到响应体结束。保留 FFmpeg 阶段及原生码，两条路径仍以 eof 触发重连。
        if result == av::AVERROR_EOF {
            return Err(MediaError {
                native_code: Some(result),
                ..MediaError::new(stage, "eof", "直播解封装已结束")
            });
        }
        if result < 0 {
            return Err(MediaError {
                native_code: Some(result),
                ..MediaError::new(stage, "invalid_input", "直播解封装失败")
            });
        }
        Ok(())
    }
}

#[test]
fn eof_preserves_http_or_demux_origin_after_buffered_packets() {
    let body_end = Some(network("eof", "直播 HTTP 响应体已结束"));
    Network::check_result("read", 0, body_end, false).unwrap();
    let eof = av::AVERROR_EOF;
    let http = Network::check_result("read", eof, body_end, false).unwrap_err();
    assert_eq!(
        (http.kind, http.stage, http.native_code),
        ("eof", "network", None)
    );
    for stage in ["open", "probe", "read"] {
        let demux = Network::check_result(stage, eof, None, false).unwrap_err();
        assert_eq!(
            (demux.kind, demux.stage, demux.native_code),
            ("eof", stage, Some(eof))
        );
    }
}
