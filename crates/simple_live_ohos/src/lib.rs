//! 通过 C ABI 为鸿蒙客户端提供共享业务接口与增量媒体解封装。
#![allow(clippy::missing_safety_doc)]

pub mod cabi;
pub mod demux;
pub mod handles;
pub mod vault;

#[cfg(test)]
mod tests;
