//! 用同一份 SVG 生成桌面应用、标题栏和安装器的图标。
use resvg::{tiny_skia, usvg};
use std::{error::Error, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn png(icon: &usvg::Tree, size: u32) -> Result<Vec<u8>> {
    let scale = size as f32 / icon.size().width();
    let mut bitmap = tiny_skia::Pixmap::new(size, size).ok_or("无效的图标尺寸")?;
    resvg::render(
        icon,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut bitmap.as_mut(),
    );
    Ok(bitmap.encode_png()?)
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = root.join("crates/player-ui/assets");
    let options = usvg::Options {
        resources_dir: Some(assets.clone()),
        ..Default::default()
    };
    let load = |name: &str| -> Result<usvg::Tree> {
        Ok(usvg::Tree::from_data(
            &fs::read(assets.join(name))?,
            &options,
        )?)
    };
    let icon = load("simple_live_desktop.svg")?;
    let macos = load("simple_live_desktop_macos.svg")?;
    fs::write(assets.join("simple_live_desktop.png"), png(&icon, 1024)?)?;
    fs::write(
        assets.join("simple_live_desktop_macos.png"),
        png(&macos, 1024)?,
    )?;
    fs::write(
        root.join("crates/simple_live_fluent/src/simple_live_desktop.png"),
        png(&icon, 64)?,
    )?;

    // ICO 的目录项为 16 字节，宽高字段为 0 时代表 256 像素。
    let sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut data = Vec::new();
    let header = 6 + sizes.len() * 16;
    for size in sizes {
        let image = png(&icon, size)?;
        ico.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((image.len() as u32).to_le_bytes());
        ico.extend(((header + data.len()) as u32).to_le_bytes());
        data.extend(image);
    }
    ico.extend(data);
    fs::write(
        root.join("apps/simple_live_desktop/assets/simple_live_desktop.ico"),
        ico,
    )?;
    Ok(())
}
