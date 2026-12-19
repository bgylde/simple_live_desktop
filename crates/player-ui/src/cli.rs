use player_core::DecoderMode;
use player_net::LiveStream;
use std::path::PathBuf;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub const HELP: &str = "\
Simple Live player-demo · macOS / Linux
  --self-test
  --input FILE --probe
  --input FILE [--decoder auto|hardware|software] --decode-only [--pts NEW_FILE]
  --input FILE 或 --input HTTP(S)地址 或 --source-file JSON
  窗口选项  --decoder auto|hardware|software  --muted  --no-audio  --volume 0..100
            --theme system|light|dark|contrast  --seconds N  --metrics NEW_FILE  --no-activate
  Space 暂停或恢复   ↑ ↓ 音量   M 静音   F 全屏   Esc 返回";

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub const HELP: &str = "\
Simple Live player-demo · Windows
  --help
  --self-test                 内存会话自检，Windows 同时核对 FFmpeg 运行库
  --pattern [窗口选项]         Windows D3D11 动态测试图
  --pattern --long-danmaku     合成超宽滚动、固定和过宽固定消息，不能与密度回放混用
  --input FILE --probe        本地文件轨道和运行库信息，输出 JSON
  --input FILE [--decoder auto|hardware|software] --decode-only [--pts NEW_FILE]
                              无窗口解码并排空，按展示顺序导出每帧微秒 PTS
  --input FILE [--decoder auto|hardware|software] [窗口选项]
                              本地 H.264 或 HEVC Main 8 位 + AAC，默认优先 D3D11VA，播完退出
  --input HTTP(S)地址 或 --source-file JSON    H.264 或 HEVC Main 8 位 + AAC 直播 FLV 或 HLS（TS、fMP4）
  直播可选  --alternate 地址  --refresh-file JSON  --switch-to 地址 或 --switch-file JSON
            N 切换直播源，可用 --switch-every-ms N --switch-count N 自动往返
            Space 暂停并断开连接，再次按下重新连接。含密钥时只用 JSON 文件
  视频播放  --volume 0..100   --muted   --no-audio   --no-danmaku   --no-activate
            A 切到下一台输出设备，R 恢复系统默认输出（仅当前播放器）
  本地窗口测试  --simulate unsupported|device-lost   --pause-at N（从 1 开始）
  遮挡测试  --occlude-after N:MS  提交 N 帧后单次模拟遮挡 1..5000 ms，0 帧表示开播前
  窗口选项  --seconds N  --theme system|light|dark|contrast  --metrics NEW_FILE
            --opaque  --reduced-motion  --danmaku 0..500  --seed N
            F10 截图（含当前弹幕）   F3 / Shift+F10 仅视频   Tab / Shift+Tab 移动焦点
            I 诊断信息   N 切换直播线路或重试
  Space 暂停   D / F9 弹幕   P 弹幕设置   ↑ ↓ 音量   M 静音
  F / Enter / F11 全屏   W / F12 铺满   T / F8 小窗   Esc 返回";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
    Contrast,
}

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub input: Option<PathBuf>,
    pub live: Option<Box<LiveOptions>>,
    pub seconds: Option<u32>,
    pub theme: Theme,
    pub metrics: Option<PathBuf>,
    pub decoder: DecoderMode,
    pub simulation: Option<Simulation>,
    pub pause_at: Option<u64>,
    pub occlude_after: Option<(u64, u32)>,
    pub volume: Option<u8>,
    pub muted: bool,
    pub gamepad: bool,
    pub mouse_back: bool,
    pub no_audio: bool,
    pub no_danmaku: bool,
    pub long_danmaku: bool,
    pub danmaku: Option<usize>,
    pub seed: Option<u64>,
    pub opaque: bool,
    pub reduced_motion: bool,
    pub no_activate: bool,
}

#[derive(Debug, PartialEq)]
pub struct LiveOptions {
    pub primary: LiveStream,
    pub switch: Option<LiveStream>,
    pub alternate: Option<LiveStream>,
    pub refresh: Option<LiveStream>,
    pub automatic: Option<(u32, u32)>,
}

fn url(raw: &str) -> Result<LiveStream, &'static str> {
    LiveStream::parse(raw).map_err(|_| "直播地址无效，仅支持 HTTP(S)")
}

fn source_file(path: &str) -> Result<LiveStream, &'static str> {
    if path.contains("://") || path.starts_with(r"\\") || path.starts_with("//") {
        return Err("直播配置必须是本地文件");
    }
    LiveStream::from_file(path.as_ref()).map_err(|_| "直播配置不可用或格式错误")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Simulation {
    Unsupported,
    DeviceLost,
}

#[derive(Debug, PartialEq)]
pub enum Run {
    Help,
    SelfTest,
    Window(Options),
    Probe(PathBuf),
    DecodeOnly {
        input: PathBuf,
        decoder: DecoderMode,
        pts: Option<PathBuf>,
    },
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Run, &'static str> {
    let mut args = args.into_iter();
    let mut mode = None;
    let mut options = Options::default();
    let mut theme = None;
    let mut decoder = None;
    let mut pts = None;
    let mut probe = false;
    let mut decode = false;
    let mut live = None;
    let mut alternate = None;
    let mut switch = None;
    let mut refresh = None;
    let mut every = None;
    let mut count = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" | "--self-test" | "--pattern" | "--source-file" | "--input" => {
                if mode.is_some() {
                    return Err("只能选择一个运行模式");
                }
                if arg == "--source-file" {
                    live = Some(source_file(&value(&mut args)?)?);
                } else if arg == "--input" {
                    let raw = value(&mut args)?;
                    if raw.contains("://") {
                        live = Some(url(&raw)?);
                    } else {
                        options.input = Some(raw.into());
                    }
                }
                mode = Some(arg);
            }
            "--probe" if !probe => probe = true,
            "--alternate" if alternate.is_none() => alternate = Some(url(&value(&mut args)?)?),
            "--refresh-file" if refresh.is_none() => {
                refresh = Some(source_file(&value(&mut args)?)?)
            }
            "--switch-to" if switch.is_none() => switch = Some(url(&value(&mut args)?)?),
            "--switch-file" if switch.is_none() => switch = Some(source_file(&value(&mut args)?)?),
            "--switch-every-ms" if every.is_none() => {
                every = Some(
                    value(&mut args)?
                        .parse::<u32>()
                        .ok()
                        .filter(|n| *n >= 100)
                        .ok_or("自动切换间隔至少 100 ms")?,
                )
            }
            "--switch-count" if count.is_none() => {
                count = Some(
                    value(&mut args)?
                        .parse::<u32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("切换次数应为正整数")?,
                )
            }
            "--decode-only" if !decode => decode = true,
            "--pts" if pts.is_none() => pts = Some(value(&mut args)?.into()),
            "--decoder" if decoder.is_none() => {
                decoder = Some(match value(&mut args)?.as_str() {
                    "auto" => DecoderMode::Auto,
                    "hardware" => DecoderMode::Hardware,
                    "software" => DecoderMode::Software,
                    _ => return Err("解码模式应为 auto、software 或 hardware"),
                });
            }
            "--simulate" if options.simulation.is_none() => {
                options.simulation = Some(match value(&mut args)?.as_str() {
                    "unsupported" => Simulation::Unsupported,
                    "device-lost" => Simulation::DeviceLost,
                    _ => return Err("仅支持模拟 unsupported 或 device-lost"),
                });
            }
            "--volume" if options.volume.is_none() => {
                options.volume = Some(
                    value(&mut args)?
                        .parse::<u8>()
                        .ok()
                        .filter(|v| *v <= 100)
                        .ok_or("音量应为 0 至 100")?,
                );
            }
            "--muted" if !options.muted => options.muted = true,
            "--no-audio" if !options.no_audio => options.no_audio = true,
            "--no-danmaku" if !options.no_danmaku => options.no_danmaku = true,
            "--long-danmaku" if !options.long_danmaku => options.long_danmaku = true,
            "--danmaku" if options.danmaku.is_none() => {
                options.danmaku = Some(
                    value(&mut args)?
                        .parse::<usize>()
                        .ok()
                        .filter(|&v| v <= 500)
                        .ok_or("同屏弹幕目标为 0 至 500")?,
                );
            }
            "--seed" if options.seed.is_none() => {
                options.seed = Some(value(&mut args)?.parse().map_err(|_| "种子需为非负整数")?);
            }
            "--opaque" if !options.opaque => options.opaque = true,
            "--reduced-motion" if !options.reduced_motion => options.reduced_motion = true,
            "--no-activate" if !options.no_activate => options.no_activate = true,
            "--occlude-after" if options.occlude_after.is_none() => {
                let spec = value(&mut args)?;
                let (frames, ms) = spec.split_once(':').ok_or("--occlude-after 需要 N:MS")?;
                options.occlude_after = Some((
                    frames.parse().map_err(|_| "触发帧数应为非负整数")?,
                    ms.parse()
                        .ok()
                        .filter(|ms| (1..=5000).contains(ms))
                        .ok_or("遮挡时长应为 1..5000 毫秒")?,
                ));
            }
            "--pause-at" if options.pause_at.is_none() => {
                options.pause_at = Some(
                    value(&mut args)?
                        .parse()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("--pause-at 需要正整数")?,
                );
            }
            "--seconds" if options.seconds.is_none() => {
                options.seconds = Some(
                    value(&mut args)?
                        .parse::<u32>()
                        .ok()
                        .filter(|v| *v > 0)
                        .ok_or("--seconds 需要正整数")?,
                );
            }
            "--metrics" if options.metrics.is_none() => {
                options.metrics = Some(value(&mut args)?.into());
            }
            "--theme" if theme.is_none() => {
                theme = Some(match value(&mut args)?.as_str() {
                    "system" => Theme::System,
                    "dark" => Theme::Dark,
                    "light" => Theme::Light,
                    "contrast" => Theme::Contrast,
                    _ => return Err("主题应为 system、light、dark 或 contrast"),
                });
            }
            _ => return Err("参数未知或重复"),
        }
    }
    let audio = options.volume.is_some() || options.muted;
    let local_test =
        options.simulation.is_some() || options.pause_at.is_some() || audio || options.no_audio;
    let window = options.seconds.is_some()
        || options.metrics.is_some()
        || theme.is_some()
        || local_test
        || options.no_danmaku
        || options.no_activate
        || options.occlude_after.is_some()
        || options.opaque
        || options.reduced_motion
        || options.danmaku.is_some()
        || options.seed.is_some();
    options.theme = theme.unwrap_or_default();
    if (probe || decode || decoder.is_some() || local_test)
        && options.input.is_none()
        && live.is_none()
        || live.is_some() && (probe || decode || options.pause_at.is_some())
        || live.is_none() && (alternate.is_some() || switch.is_some() || refresh.is_some())
        || every.is_some() != count.is_some()
        || count.is_some() && switch.is_none()
        || options.simulation.is_some() && decoder == Some(DecoderMode::Software)
        || options.no_audio && audio
        || options.no_danmaku && options.danmaku.is_some()
        || options.long_danmaku
            && (mode.as_deref() != Some("--pattern")
                || options.danmaku.is_some()
                || options.no_danmaku
                || options.seed.is_some())
        || pts.is_some() && !decode
        || probe && (decode || decoder.is_some())
        || (probe || decode) && window
    {
        return Err("输入、解码或窗口选项冲突");
    }
    options.decoder = decoder.unwrap_or_default();
    options.live = live.map(|primary| {
        Box::new(LiveOptions {
            primary,
            alternate,
            switch,
            refresh,
            automatic: every.zip(count),
        })
    });
    match mode.as_deref() {
        Some("--help" | "-h") if !window => Ok(Run::Help),
        Some("--self-test") if !window => Ok(Run::SelfTest),
        Some("--source-file") => Ok(Run::Window(options)),
        Some("--input") if probe => Ok(Run::Probe(options.input.unwrap())),
        Some("--input") if decode => Ok(Run::DecodeOnly {
            input: options.input.unwrap(),
            decoder: options.decoder,
            pts,
        }),
        Some("--pattern" | "--input") => Ok(Run::Window(options)),
        _ => Err("请选择运行模式，窗口选项仅支持 --pattern 或 --input 播放"),
    }
}

fn value(args: &mut impl Iterator<Item = String>) -> Result<String, &'static str> {
    args.next()
        .filter(|s| !s.is_empty() && !s.starts_with("--"))
        .ok_or("缺少参数值")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &str) -> Result<Run, &'static str> {
        parse(args.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn occlusion_simulation_is_window_only_and_bounded() {
        for source in ["--input sample.flv", "--pattern"] {
            let Ok(Run::Window(options)) = run(&format!("{source} --occlude-after 0:450")) else {
                panic!()
            };
            assert_eq!(options.occlude_after, Some((0, 450)));
        }
        for spec in [
            "1",
            "0:0",
            "0:5001",
            "-1:3",
            "3:2:1",
            "2:4 --occlude-after 1:3",
        ] {
            assert!(run(&format!("--pattern --occlude-after {spec}")).is_err());
        }
        assert!(run("--input sample.flv --probe --occlude-after 1:1").is_err());
    }

    #[test]
    fn live_is_explicit_and_debug_is_sanitized() {
        let live=run("--input http://127.0.0.1/live.flv?canary=secret --switch-to https://localhost/b --switch-every-ms 3000 --switch-count 100 --no-activate").unwrap();
        assert!(!format!("{live:?}").contains("canary"));
        let Run::Window(options) = live else { panic!() };
        assert_eq!(options.live.unwrap().automatic, Some((3000, 100)));
        for invalid in [
            "--input file://path",
            "--input http://localhost/ --probe",
            "--input https://localhost/ --decode-only",
            "--input a --switch-to http://localhost/",
            "--pattern --switch-count 1",
            "--input https://localhost/ --switch-count 1 --switch-every-ms 3000",
        ] {
            assert!(run(invalid).is_err());
        }
    }

    #[test]
    fn modes_and_limits() {
        assert_eq!(run("--help"), Ok(Run::Help));
        assert_eq!(run("--self-test"), Ok(Run::SelfTest));
        assert_eq!(
            run("--input example.flv --decoder hardware --simulate device-lost --pause-at 1"),
            Ok(Run::Window(Options {
                input: Some("example.flv".into()),
                decoder: DecoderMode::Hardware,
                simulation: Some(Simulation::DeviceLost),
                pause_at: Some(1),
                ..Default::default()
            }))
        );
        assert_eq!(run("--probe --input a.flv"), Ok(Run::Probe("a.flv".into())));
        assert_eq!(
            run("--input a.flv --decode-only --pts b --decoder software"),
            Ok(Run::DecodeOnly {
                input: "a.flv".into(),
                decoder: DecoderMode::Software,
                pts: Some("b".into())
            })
        );
        assert_eq!(
            run("--input a --decoder auto"),
            Ok(Run::Window(Options {
                input: Some("a".into()),
                ..Default::default()
            }))
        );
        assert_eq!(
            run("--seconds 30 --pattern --metrics a/b --theme light"),
            Ok(Run::Window(Options {
                seconds: Some(30),
                metrics: Some("a/b".into()),
                theme: Theme::Light,
                ..Default::default()
            }))
        );
    }

    #[test]
    fn repeatable_overlay_is_only_for_windows() {
        let Run::Window(w) =
            run("--pattern --theme contrast --opaque --reduced-motion --danmaku 200 --seed 42")
                .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            (w.danmaku, w.seed, w.theme),
            (Some(200), Some(42), Theme::Contrast)
        );
        assert!(w.opaque && w.reduced_motion);
        for args in [
            "--pattern --danmaku 501",
            "--pattern --danmaku 50 --no-danmaku",
            "--pattern --long-danmaku --no-danmaku",
            "--pattern --long-danmaku --danmaku 50",
            "--pattern --long-danmaku --seed 42",
            "--input a --long-danmaku",
            "--pattern --seed -1",
            "--self-test --seed 42",
            "--pattern --danmaku 1 --danmaku 0",
            "--input test --probe --danmaku 200",
        ] {
            assert!(run(args).is_err(), "{args}");
        }
    }

    #[test]
    fn audio_options() {
        let Run::Window(o) =
            run("--input a --volume 10 --muted --no-danmaku --no-activate").unwrap()
        else {
            panic!()
        };
        assert!(o.muted && o.no_danmaku && o.no_activate && o.volume == Some(10));
        for extra in [
            "--volume 101",
            "--volume -1",
            "--volume 10 --volume 20",
            "--no-audio --muted",
            "--probe --muted",
            "--decode-only --volume 0",
        ] {
            assert!(run(&format!("--input a {extra}")).is_err());
        }
    }

    #[test]
    fn reject_ambiguous_or_missing_input() {
        for args in [
            "",
            "--pattern --self-test",
            "--seconds 2",
            "--theme system --help",
            "--pattern --seconds 0",
            "--pattern --seconds -1",
            "--pattern --metrics --theme",
            "--input",
            "--pattern --theme dark --theme light",
            "--bad",
            "--self-test --seconds 1",
            "--probe",
            "--input a --pts b",
            "--input a --probe --metrics b",
            "--input a --decode-only --probe",
            "--pattern --decoder auto",
            "--input a --decoder foo",
            "--input a --decoder auto --decoder software",
            "--input a --decode-only --theme dark",
            "--input a --input b",
            "--input a --simulate unsupported --decoder software",
            "--input a --simulate bad",
            "--input a --pause-at 0",
            "--input a --decode-only --simulate device-lost",
            "--pattern --simulate unsupported",
            "--input a --probe --pause-at 1",
        ] {
            assert!(run(args).is_err(), "{args}");
        }
    }
}
