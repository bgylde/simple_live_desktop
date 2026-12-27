use crate::model::platform;
use std::{ffi::OsString, path::PathBuf};

const HELP: &str = concat!(
    "Simple Live ",
    env!("CARGO_PKG_VERSION"),
    "\n",
    "  --site bilibili|douyu|huya|douyin\n",
    "  --room 房间号、公开链接或分享文案\n",
    "  --new-window  本次启动使用独立播放窗口\n",
    "  --muted  本次启动静音\n",
    "  --metrics 新文件  首个播放窗口的性能记录\n",
    "  --offline  禁止网络访问\n",
    "  --data-dir 目录  指定数据目录（在程序目录放置 data 文件夹或 .portable 文件可启用便携模式）\n",
    "  --import-uwp 数据库快照文件  导入后退出\n",
    "  --preview-uwp-settings settings.dat  预览可迁移的设置\n",
    "  --import-uwp-settings settings.dat  覆盖对应设置并合并屏蔽词后退出"
);

#[derive(Default)]
pub(crate) struct Args {
    pub(crate) offline: bool,
    pub(crate) new_window: bool,
    pub(crate) data: Option<PathBuf>,
    pub(crate) import: Option<PathBuf>,
    pub(crate) settings_snapshot: Option<(PathBuf, bool)>,
    pub(crate) room: Option<String>,
    pub(crate) muted: bool,
    pub(crate) metrics: Option<PathBuf>,
    pub(crate) site: Option<usize>,
}

pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> anyhow::Result<Option<Args>> {
    let mut out = Args::default();
    while let Some(key) = args.next() {
        let mut value = || args.next().ok_or_else(|| anyhow::anyhow!("缺少参数值"));
        match key.to_str() {
            Some("--offline") => out.offline = true,
            Some("--data-dir") => out.data = Some(value()?.into()),
            Some("--import-uwp") => out.import = Some(value()?.into()),
            Some("--preview-uwp-settings" | "--import-uwp-settings") => {
                anyhow::ensure!(out.settings_snapshot.is_none(), "一次只能选择一份设置快照");
                out.settings_snapshot = Some((value()?.into(), key == "--import-uwp-settings"));
            }
            Some("--site") => {
                out.site = Some(
                    platform(&value()?.to_string_lossy())
                        .ok_or_else(|| anyhow::anyhow!("未知平台"))?,
                )
            }
            Some("--metrics") => out.metrics = Some(value()?.into()),
            Some("--new-window") => out.new_window = true,
            Some("--muted") => out.muted = true,
            Some("--room") => out.room = Some(value()?.to_string_lossy().into_owned()),
            Some("--help" | "-h") => {
                println!("{HELP}");
                return Ok(None);
            }
            _ => anyhow::bail!("未知参数，请查阅 --help"),
        }
    }
    anyhow::ensure!(
        out.settings_snapshot.is_none() || out.import.is_none(),
        "数据库和设置请分开导入"
    );
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> anyhow::Result<Option<Args>> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn startup_options_keep_unicode_and_spaces() {
        let args = parse_args(&[
            "--room",
            "我的分享 123",
            "--site",
            "douyu",
            "--data-dir",
            "独立 目录",
            "--new-window",
            "--muted",
            "--offline",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(args.site, platform("douyu"));
        assert_eq!(args.room.as_deref(), Some("我的分享 123"));
        assert_eq!(args.data, Some(PathBuf::from("独立 目录")));
        assert!(args.new_window && args.muted && args.offline);
    }

    #[test]
    fn conflicting_imports_are_rejected_before_opening_a_database() {
        assert!(parse_args(&["--import-uwp", "db", "--import-uwp-settings", "settings"]).is_err());
        assert!(
            parse_args(&["--preview-uwp-settings", "a", "--import-uwp-settings", "b"]).is_err()
        );
    }

    #[test]
    fn help_and_invalid_input_do_not_launch_the_app() {
        assert!(parse_args(&["--help"]).unwrap().is_none());
        assert!(parse_args(&["--site", "unknown"]).is_err());
        assert!(parse_args(&["--room"]).is_err());
        assert!(parse_args(&["--bad"]).is_err());
    }
}
