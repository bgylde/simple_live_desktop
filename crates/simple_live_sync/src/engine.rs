//! 统一双向同步引擎：合并策略、本地 ZIP 整包导入导出、WebDAV 与局域网编排。
pub mod local;
pub mod merge;
pub mod webdav;

pub use merge::{MergeOutput, SyncReport, merge_bundles, overlay_bundle};
pub use simple_live_store::{SyncBundle, SyncScope};
