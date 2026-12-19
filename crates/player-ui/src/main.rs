use player_ui::cli;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use player_ui::output;

use cli::Run;
use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::parse(std::env::args().skip(1)) {
        Err(message) => {
            eprintln!("{message}。用 --help 查看用法。");
            return 2.into();
        }
        Ok(Run::Help) => println!("{}", cli::HELP),
        Ok(Run::SelfTest) => match player_core::self_test() {
            Ok(events) => {
                #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
                match player_ffmpeg::versions() {
                    Ok(versions) => println!("ffmpeg={versions:?}"),
                    Err(e) => return report(e.into()),
                }
                println!("input=memory output=headless clock=simulated");
                for event in events {
                    println!("{event:?}");
                }
            }
            Err(e) => {
                eprintln!("自检失败 {e}");
                return 3.into();
            }
        },
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        Ok(run) => {
            if let Err(e) = execute(run) {
                return report(e);
            }
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        Ok(_) => {
            eprintln!("本地媒体与渲染后端需要 Windows、macOS 或 Linux。");
            return 8.into();
        }
    }
    ExitCode::SUCCESS
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn report(error: anyhow::Error) -> ExitCode {
    if let Some(e) = error.downcast_ref::<player_ffmpeg::MediaError>() {
        eprintln!("{}", serde_json::json!(e));
        return if e.kind == "timeout" {
            7
        } else {
            e.exit_code()
        }
        .into();
    }
    eprintln!("演示失败 {error:#}");
    5.into()
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn execute(run: Run) -> anyhow::Result<()> {
    use std::io::Write;
    match run {
        Run::Probe(path) => println!("{}", serde_json::to_string(&player_ffmpeg::probe(&path)?)?),
        Run::DecodeOnly {
            input,
            decoder,
            pts,
        } => {
            let mut out = pts.as_deref().map(output).transpose()?;
            let mut write = Ok(());
            let result = player_ui::headless(&input, decoder, |frame| {
                if let Some(file) = &mut out {
                    write = match frame.pts_us() {
                        Some(pts) => writeln!(file, "{pts}"),
                        None => writeln!(file, "null"),
                    };
                }
                write.is_ok()
            });
            write?;
            if let Some(file) = &mut out {
                file.flush()?;
            }
            println!("{}", result?);
        }
        Run::Window(options) => player_ui::run(options)?,
        _ => unreachable!(),
    }
    Ok(())
}
