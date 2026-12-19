//! 事件驱动的音频输出。解码器仅通过交错 PCM 和时间戳与设备交互。
#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod output;
#[cfg(any(windows, test))]
mod pcm;
#[cfg(any(windows, test))]
mod playhead;
#[cfg(windows)]
mod wasapi;

#[cfg(windows)]
pub use engine::{
    Control, OutputPreference, SegmentChange, Snapshot, State, spawn, spawn_recoverable,
    spawn_with_output,
};
#[cfg(windows)]
pub use pcm::Producer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    pub channels: u16,
    pub mask: u32,
}
