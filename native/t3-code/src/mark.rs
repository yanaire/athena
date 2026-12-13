//! The same light mark as athena-t3/run.mjs (assets/icon-light.png).
//! Keep it next to the Rust source so a native-only checkout still builds.
use eframe::egui::IconData;
use std::sync::OnceLock;

pub fn icon() -> IconData {
    static MARK: OnceLock<IconData> = OnceLock::new();
    MARK.get_or_init(|| {
        let image = image::load_from_memory_with_format(
            include_bytes!("athena.png"),
            image::ImageFormat::Png,
        )
        .expect("bundled Athena logo is a PNG");
        let image = image.resize_exact(192, 192, image::imageops::FilterType::Triangle);
        IconData {
            rgba: image.into_rgba8().into_raw(),
            width: 192,
            height: 192,
        }
    })
    .clone()
}

#[cfg(test)]
mod tests {
    #[test]
    fn athena_mark_survives_native_and_sidebar_reuse() {
        let app = super::icon();
        assert_eq!(
            (app.width, app.height, app.rgba.len()),
            (192, 192, 192 * 192 * 4)
        );
        assert!(app.rgba.as_chunks::<4>().0.iter().all(|c| c[3] == 255));
        assert!(
            app.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|c| c[0] > c[2].saturating_add(20))
        );
        assert_eq!(app.rgba, super::icon().rgba);
    }
}
