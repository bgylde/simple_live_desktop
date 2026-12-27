//! 桌面端数据目录解析：优先级为命令行 `--data-dir` > 程序目录便携模式 > 系统默认目录。
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Source {
    Cli,
    Portable,
    Default,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Resolved {
    pub(crate) path: PathBuf,
    pub(crate) source: Source,
}

#[cfg(target_os = "linux")]
fn linux_data_home(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    // XDG 路径必须是绝对路径，避免从不同目录启动时产生多份数据库。
    xdg.filter(|p| p.is_absolute()).or_else(|| {
        home.filter(|p| p.is_absolute())
            .map(|p| p.join(".local/share"))
    })
}

pub(crate) fn default_data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().map(|dir| dir.join("Library/Application Support"));
    #[cfg(target_os = "linux")]
    let base = linux_data_home(
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::home_dir(),
    );
    base.map(|dir| dir.join(env!("CARGO_PKG_NAME")))
}

/// 当程序目录存在 `data` 文件夹或 `.portable` 标记文件时，启用便携模式并使用 `<exe_dir>/data`。
pub(crate) fn portable_dir(exe_dir: &Path) -> Option<PathBuf> {
    let data = exe_dir.join("data");
    if data.is_dir() || exe_dir.join(".portable").is_file() {
        return Some(data);
    }
    None
}

pub(crate) fn resolve(
    cli_data: Option<PathBuf>,
    exe_dir: Option<&Path>,
    default_dir: Option<PathBuf>,
) -> Option<Resolved> {
    if let Some(path) = cli_data {
        return Some(Resolved {
            path,
            source: Source::Cli,
        });
    }
    if let Some(path) = exe_dir.and_then(portable_dir) {
        return Some(Resolved {
            path,
            source: Source::Portable,
        });
    }
    default_dir.map(|path| Resolved {
        path,
        source: Source::Default,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_uses_only_absolute_data_paths() {
        let home = Some(PathBuf::from("/home/demo"));
        let xdg = Some(PathBuf::from("/data/中文 目录"));
        assert_eq!(linux_data_home(xdg.clone(), home.clone()), xdg);
        for invalid in [None, Some("".into()), Some("relative/path".into())] {
            assert_eq!(
                linux_data_home(invalid, home.clone()),
                Some("/home/demo/.local/share".into())
            );
        }
        assert!(linux_data_home(None, None).is_none());
        assert!(linux_data_home(None, Some("relative".into())).is_none());
    }

    #[test]
    fn cli_data_dir_overrides_portable_and_default() {
        let exe = tempfile::tempdir().unwrap();
        fs::create_dir(exe.path().join("data")).unwrap();
        fs::write(exe.path().join(".portable"), "").unwrap();
        let cli = PathBuf::from("custom-data");
        let default = PathBuf::from("system-default");
        assert_eq!(
            resolve(Some(cli.clone()), Some(exe.path()), Some(default)),
            Some(Resolved {
                path: cli,
                source: Source::Cli,
            })
        );
    }

    #[test]
    fn existing_data_directory_enables_portable_mode() {
        let exe = tempfile::tempdir().unwrap();
        let data = exe.path().join("data");
        fs::create_dir(&data).unwrap();
        assert_eq!(
            resolve(None, Some(exe.path()), Some(PathBuf::from("default"))),
            Some(Resolved {
                path: data,
                source: Source::Portable,
            })
        );
    }

    #[test]
    fn portable_marker_file_enables_portable_data_directory() {
        let exe = tempfile::tempdir().unwrap();
        fs::write(exe.path().join(".portable"), "").unwrap();
        assert_eq!(
            resolve(None, Some(exe.path()), Some(PathBuf::from("default"))),
            Some(Resolved {
                path: exe.path().join("data"),
                source: Source::Portable,
            })
        );
    }

    #[test]
    fn regular_file_named_data_without_marker_does_not_enable_portable_mode() {
        let exe = tempfile::tempdir().unwrap();
        fs::write(exe.path().join("data"), "not a directory").unwrap();
        let default = PathBuf::from("system-default");
        assert_eq!(
            resolve(None, Some(exe.path()), Some(default.clone())),
            Some(Resolved {
                path: default,
                source: Source::Default,
            })
        );
    }

    #[test]
    fn falls_back_to_default_dir_when_no_portable_marker_exists() {
        let exe = tempfile::tempdir().unwrap();
        let default = PathBuf::from("system-default");
        assert_eq!(
            resolve(None, Some(exe.path()), Some(default.clone())),
            Some(Resolved {
                path: default,
                source: Source::Default,
            })
        );
    }
}
