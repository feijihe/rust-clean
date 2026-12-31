use image::{
    ExtendedColorType,
    codecs::ico::{IcoEncoder, IcoFrame},
};
use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg,
};
use std::{env, error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    const LOGO: &str = "../../assets/rustclean.svg";
    println!("cargo:rerun-if-changed={LOGO}");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let tree = usvg::Tree::from_data(&fs::read(LOGO)?, &usvg::Options::default())?;
    let mut frames = Vec::new();
    for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
        let mut pixels = Pixmap::new(size, size).unwrap();
        let scale = size as f32 / tree.size().width();
        resvg::render(
            &tree,
            Transform::from_scale(scale, scale),
            &mut pixels.as_mut(),
        );
        frames.push(IcoFrame::with_encoded(
            pixels.encode_png()?,
            size,
            size,
            ExtendedColorType::Rgba8,
        )?);
    }
    let icon = out.join("rustclean.ico");
    IcoEncoder::new(fs::File::create(&icon)?).encode_images(&frames)?;

    // GPUI's Windows backend loads group icon resource 1 for the window class.
    let rc = out.join("rustclean.rc");
    fs::write(&rc, "1 ICON \"rustclean.ico\"\n")?;
    embed_resource::compile_for(&rc, ["rustclean"], embed_resource::NONE)
        .manifest_required()
        .expect("Failed to embed RustClean icon");
    Ok(())
}
