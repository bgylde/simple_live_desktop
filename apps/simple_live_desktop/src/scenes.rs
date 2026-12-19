//! 仅用于合成目录的离屏对照。发行构建没有此模块，不能触发额外 GPU 读回。
use gpui::{App, AppContext};
use std::{
    fs::File,
    io::{BufWriter, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) fn install(cx: &mut App) {
    let mut index = 0;
    let busy = Arc::new(AtomicBool::new(false));
    cx.intercept_keystrokes(move |event, window, cx| {
        if event.keystroke.key != "f7" || index >= 24 {
            return;
        }
        if busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let busy = busy.clone();
        index += 1;
        let id = index;
        cx.stop_propagation();
        // 只对已经完成布局的 GPUI 场景重新绘制。视频交换链和系统材质不在其中。
        let Ok(pixels) = window.render_to_image() else {
            busy.store(false, Ordering::Release);
            println!("scene_failed={id}");
            return;
        };
        cx.background_spawn(async move {
            let save = || -> anyhow::Result<()> {
                let mut output = BufWriter::new(File::create_new(format!("scene-{id}.png"))?);
                pixels.write_to(&mut output, image::ImageFormat::Png)?;
                output.flush()?;
                Ok(())
            };
            let result = save();
            busy.store(false, Ordering::Release);
            if result.is_ok() {
                println!("scene_ready={id}");
            } else {
                println!("scene_failed={id}");
            }
        })
        .detach();
    })
    .detach();
}
