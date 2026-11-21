//! Live round-trip for image handling — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    use blr::error::BlError;
    use blr::project::BlendProject;
    use blr::pyo3::Python;
    use blr::runtime::BlenderSession;
    use blr::types::Image;

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn image_handling_round_trip() {
        use blr::raw::blr_sys::bpy::types::ImageMethods;
        use blr::types::ImageExt;

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let access = session.access(py).expect("access");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let dir = tempfile::tempdir().expect("temp dir");

            // Create a 4x4 image; generated ImageMethods::size reports [width, height].
            let image = Image::try_new(access, "Tex", 4, 4).expect("new image");
            assert_eq!(
                image.size(py).expect("size"),
                [4, 4],
                "new image should retain its requested dimensions"
            );

            // Pixels round-trip (RGBA = 4 channels).
            let pixels = vec![0.5_f32; 4 * 4 * 4];
            image.write_pixels(access, &pixels).expect("write pixels");
            let read = image.read_pixels(access).expect("read pixels");
            assert_eq!(
                read.len(),
                pixels.len(),
                "read_pixels should return every written RGBA component"
            );
            for (got, want) in read.iter().zip(pixels.iter()) {
                assert!((got - want).abs() < 1e-6, "pixel: got {got} want {want}");
            }

            // Length mismatch -> ValueError.
            let bad = image.write_pixels(access, &[0.0_f32; 3]);
            assert!(
                matches!(bad, Err(BlError::ValueError(_))),
                "write_pixels should reject a buffer with the wrong length"
            );

            // Save to disk, then load it back.
            let path = dir.path().join("tex.png");
            image.save_as(access, &path).expect("save");
            assert!(path.exists(), "save_as must write a file");
            let loaded = Image::load(access, &path).expect("load");
            // The loaded image must be a real Image datablock with the saved dimensions (not just a
            // file reference with no readable metadata).
            assert_eq!(
                loaded.size(py).expect("loaded image size"),
                [4, 4],
                "loaded image must retain the dimensions it was saved with"
            );

            // Resize changes the reported size.
            image.resize(access, 8, 8).expect("resize");
            assert_eq!(
                image.size(py).expect("size after resize"),
                [8, 8],
                "resize should update the image dimensions"
            );

            // Lookup hit/miss.
            assert!(
                Image::try_from_name(access, "Tex")
                    .expect("lookup")
                    .is_some(),
                "an image should be found under its name"
            );
            assert!(
                Image::try_from_name(access, "Nope")
                    .expect("lookup missing")
                    .is_none(),
                "an unknown image name should return no image"
            );
        });
    }
}
