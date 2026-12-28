fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(all(windows, feature = "gpui-ui"))]
    windows_resources().expect("could not embed Glosser's Windows icon and version");
}

#[cfg(all(windows, feature = "gpui-ui"))]
fn windows_resources() -> Result<(), Box<dyn std::error::Error>> {
    use image::{
        codecs::ico::{IcoEncoder, IcoFrame},
        ExtendedColorType,
    };
    use resvg::{tiny_skia, usvg};
    use std::{env, fs, path::PathBuf};

    println!("cargo:rerun-if-changed=packaging/AppIcon.svg");
    println!("cargo:rerun-if-changed=packaging/windows/Glosser.rc.in");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let tree = usvg::Tree::from_data(include_bytes!("packaging/AppIcon.svg"), &Default::default())?;
    let mut frames = Vec::new();
    for size in [16, 20, 24, 32, 40, 48, 64, 128, 256] {
        let mut pixels = tiny_skia::Pixmap::new(size, size).unwrap();
        let scale = size as f32 / tree.size().width();
        let transform = tiny_skia::Transform::from_scale(scale, scale);
        resvg::render(&tree, transform, &mut pixels.as_mut());
        frames.push(IcoFrame::with_encoded(
            pixels.encode_png()?,
            size,
            size,
            ExtendedColorType::Rgba8,
        )?);
    }
    IcoEncoder::new(fs::File::create(out.join("Glosser.ico"))?).encode_images(&frames)?;

    let resource = out.join("Glosser.rc");
    let contents = format!(
        include_str!("packaging/windows/Glosser.rc.in"),
        version = env!("CARGO_PKG_VERSION"),
        major = env!("CARGO_PKG_VERSION_MAJOR"),
        minor = env!("CARGO_PKG_VERSION_MINOR"),
        patch = env!("CARGO_PKG_VERSION_PATCH"),
    );
    fs::write(&resource, contents)?;
    embed_resource::compile_for(
        &resource,
        ["glosser"],
        embed_resource::ParamsIncludeDirs([&out]),
    )
    .manifest_required()?;
    Ok(())
}
