//! 解码线程独占的 Core Audio 输出。系统回调只归还缓冲区，不解码、不分配内存。
use anyhow::{Result, ensure};
use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

const BUFFERS: usize = 8;
const CHANNELS: usize = 2;
const SAMPLES: usize = 480 * CHANNELS; // 每块最多 10 ms
const CAPACITY: u32 = (SAMPLES * size_of::<f32>()) as u32;

// AudioToolbox/AudioQueue.h 和 CoreAudioTypes/CoreAudioBaseTypes.h。
type Queue = *mut c_void;

#[repr(C)]
struct AudioStreamBasicDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

// 只访问 AudioQueueBuffer 的固定前缀。变码率包描述字段由系统管理。
#[repr(C)]
struct Buffer {
    capacity: u32,
    data: *mut u8,
    size: u32,
    user_data: *mut c_void,
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(
        format: *const AudioStreamBasicDescription,
        callback: unsafe extern "C" fn(*mut c_void, Queue, *mut Buffer),
        context: *mut c_void,
        run_loop: *const c_void,
        mode: *const c_void,
        flags: u32,
        queue: *mut Queue,
    ) -> i32;
    fn AudioQueueAllocateBuffer(queue: Queue, size: u32, buffer: *mut *mut Buffer) -> i32;
    fn AudioQueueEnqueueBuffer(
        queue: Queue,
        buffer: *mut Buffer,
        packets: u32,
        descriptions: *const c_void,
    ) -> i32;
    fn AudioQueueStart(queue: Queue, time: *const c_void) -> i32;
    fn AudioQueueDispose(queue: Queue, immediate: u8) -> i32;
}

unsafe extern "C" fn returned(_: *mut c_void, _: Queue, buffer: *mut Buffer) {
    // SAFETY: 系统只交还已提交的缓冲区，user_data 一直指向对应的原子计数。
    // 释放标记后不再访问该缓冲区。同步销毁队列前不会释放计数。
    let frames = unsafe { &*(*buffer).user_data.cast::<AtomicU32>() };
    frames.store(0, Ordering::Release);
}

fn check(status: i32) -> Result<()> {
    ensure!(status == 0, "Core Audio 输出失败，OSStatus {status}");
    Ok(())
}

pub(super) struct Output {
    queue: Queue,
    buffers: [*mut Buffer; BUFFERS],
    pending: Arc<[AtomicU32; BUFFERS]>,
    next: usize,
    submitted: u64,
    started: bool,
}

impl Output {
    pub(super) fn new() -> Result<Self> {
        let format = AudioStreamBasicDescription {
            sample_rate: 48_000.,
            format_id: u32::from_be_bytes(*b"lpcm"),
            format_flags: 1 | (1 << 3), // Float | Packed，交错、小端
            bytes_per_packet: 8,
            frames_per_packet: 1,
            bytes_per_frame: 8,
            channels_per_frame: CHANNELS as u32,
            bits_per_channel: 32,
            reserved: 0,
        };
        let mut queue = ptr::null_mut();
        // SAFETY: 描述符和输出指针在调用期间有效。空 run loop 由系统调度回调。
        unsafe {
            check(AudioQueueNewOutput(
                &format,
                returned,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                0,
                &mut queue,
            ))?;
        }
        ensure!(!queue.is_null(), "Core Audio 未返回输出队列");
        let mut output = Self {
            queue,
            buffers: [ptr::null_mut(); BUFFERS],
            pending: Arc::default(),
            next: 0,
            submitted: 0,
            started: false,
        };
        for (buffer, frames) in output.buffers.iter_mut().zip(output.pending.iter()) {
            // SAFETY: 此时尚未提交任何缓冲区。即使中途出错，Drop 也会统一销毁队列。
            unsafe {
                check(AudioQueueAllocateBuffer(queue, CAPACITY, buffer))?;
                ensure!(
                    !buffer.is_null()
                        && !(**buffer).data.is_null()
                        && (**buffer).capacity >= CAPACITY,
                    "Core Audio 输出缓冲区无效"
                );
                (**buffer).user_data = ptr::from_ref(frames).cast_mut().cast();
            }
        }
        Ok(output)
    }

    /// 输入为 48 kHz 双声道交错 f32。取消时直接放弃剩余样本。
    pub(super) fn write(&mut self, samples: &[f32], stop: &AtomicBool) -> Result<()> {
        ensure!(samples.len().is_multiple_of(CHANNELS), "立体声采样帧不完整");
        for chunk in samples.chunks(SAMPLES) {
            let frames = &self.pending[self.next];
            let wait = Instant::now();
            loop {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                if frames.load(Ordering::Acquire) == 0 {
                    break;
                }
                ensure!(
                    wait.elapsed() < Duration::from_secs(2),
                    "Core Audio 输出超时"
                );
                std::thread::sleep(Duration::from_millis(3));
            }
            let buffer = self.buffers[self.next];
            let count = (chunk.len() / CHANNELS) as u32;
            let bytes = size_of_val(chunk);
            // SAFETY: 新分配或回调已归还，解码线程独占。分块保证 bytes <= CAPACITY。
            // 先标记再提交，避免覆盖同步返回的完成通知。PCM 不需要包描述。
            unsafe {
                ptr::copy_nonoverlapping(chunk.as_ptr().cast::<u8>(), (*buffer).data, bytes);
                (*buffer).size = bytes as u32;
                frames.store(count, Ordering::Release);
                check(AudioQueueEnqueueBuffer(self.queue, buffer, 0, ptr::null()))?;
            }
            self.submitted += u64::from(count);
            self.next = (self.next + 1) % BUFFERS;
            if !self.started && self.next == 3 {
                // SAFETY: 已准备三块数据，空时间戳表示立即开始。
                check(unsafe { AudioQueueStart(self.queue, ptr::null()) })?;
                self.started = true;
            }
        }
        Ok(())
    }

    /// 队列已取走的采样帧数，精度为一块 PCM，不包含声卡或蓝牙链路的延迟。
    pub(super) fn played_frames(&self) -> Option<u64> {
        let pending = self
            .pending
            .iter()
            .map(|frames| u64::from(frames.load(Ordering::Acquire)))
            .sum::<u64>();
        self.submitted.checked_sub(pending).filter(|n| *n > 0)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: 只在解码线程同步销毁，成功返回时队列已停止、回调已结束且缓冲区已释放。
        if unsafe { AudioQueueDispose(self.queue, 1) } != 0 {
            // 无法确认系统是否还会回调，保留计数以免悬垂。
            std::mem::forget(self.pending.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "需要 macOS 默认音频输出设备"]
    fn silent_queue_recycles_buffers_and_honors_cancellation() -> Result<()> {
        let mut output = Output::new()?;
        let stop = AtomicBool::new(false);
        assert!(output.write(&[0.], &stop).is_err());
        assert_eq!(output.played_frames(), None);
        output.write(&[0.; SAMPLES * (BUFFERS + 2)], &stop)?;
        assert!(output.played_frames().is_some_and(|n| n >= 960));
        stop.store(true, Ordering::Release);
        let before = output.submitted;
        output.write(&[0.; SAMPLES], &stop)?;
        assert_eq!(output.submitted, before);
        Ok(())
    }
}
