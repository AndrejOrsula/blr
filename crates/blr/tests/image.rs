//! Live image packing contract — run one test per process with Blender's `bpy` runtime.

#[cfg(test)]
mod tests {
    use blr::blr_sys::PyObjectBase;
    use blr::error::BlError;
    use blr::project::BlendProject;
    use blr::pyo3::Py;
    use blr::pyo3::PyAny;
    use blr::pyo3::Python;
    use blr::pyo3::types::PyDict;
    use blr::result::BlResult;
    use blr::runtime::BlenderSession;
    use blr::runtime::SessionAccess;
    use blr::types::Image;
    use blr::types::ImageExt;
    use std::path::Path;

    struct FailingPack(Py<PyAny>);

    impl PyObjectBase for FailingPack {
        fn __pyo3_obj(&self) -> &Py<PyAny> {
            &self.0
        }
    }

    fn unused_fake_method<T>() -> BlResult<T> {
        Err(BlError::ValueError("unused fake image method".to_owned()))
    }

    impl ImageExt for FailingPack {
        fn new(
            _access: SessionAccess<'_, '_>,
            _name: &str,
            _width: u32,
            _height: u32,
        ) -> BlResult<Self> {
            unused_fake_method()
        }

        fn load(_access: SessionAccess<'_, '_>, _filepath: impl AsRef<Path>) -> BlResult<Self> {
            unused_fake_method()
        }

        fn try_from_name(_access: SessionAccess<'_, '_>, _name: &str) -> BlResult<Option<Self>> {
            unused_fake_method()
        }

        fn read_pixels(&self, _access: SessionAccess<'_, '_>) -> BlResult<Vec<f32>> {
            unused_fake_method()
        }

        fn write_pixels(&self, _access: SessionAccess<'_, '_>, _pixels: &[f32]) -> BlResult<()> {
            unused_fake_method()
        }

        fn save_as(
            &self,
            _access: SessionAccess<'_, '_>,
            _filepath: impl AsRef<Path>,
        ) -> BlResult<()> {
            unused_fake_method()
        }

        fn resize(
            &self,
            _access: SessionAccess<'_, '_>,
            _width: u32,
            _height: u32,
        ) -> BlResult<()> {
            unused_fake_method()
        }
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn generated_image_packs_into_blend_and_keeps_pixels() {
        use blr::pyo3::types::{PyAnyMethods, PyDictMethods};

        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let access = session.access(py).expect("access");
            let _project = BlendProject::empty(&session).expect("factory reset");

            let image = Image::new(access, "PackedGenerated", 2, 2).expect("new image");
            let expected = (0_u8..16)
                .map(|index| f32::from(index) / 16.0)
                .collect::<Vec<_>>();
            image.write_pixels(access, &expected).expect("write pixels");

            image.pack_into_blend(access).expect("pack into blend");

            let packed = image
                .bind(py)
                .getattr("packed_file")
                .expect("packed_file property");
            assert!(!packed.is_none(), "Blender should retain packed image data");
            assert_eq!(
                image
                    .read_pixels(access)
                    .expect("read pixels after packing"),
                expected,
                "packing should preserve the in-memory float buffer"
            );

            let globals = PyDict::new(py);
            py.run(
                c"class FailingImage:\n    def pack(self):\n        raise RuntimeError('pack failed')\n",
                Some(&globals),
                None,
            )
            .expect("define failing pack seam");
            let failing_class = globals
                .get_item("FailingImage")
                .expect("class lookup")
                .expect("class exists");
            let failing_image = FailingPack(failing_class.call0().expect("fake image").unbind());
            let error = failing_image
                .pack_into_blend(access)
                .expect_err("an attempted pack failure must be partial mutation");
            assert!(
                matches!(
                    &error,
                    BlError::PartialMutation {
                        operation: "ImageExt::pack_into_blend",
                        completed_steps: 0,
                        source,
                } if matches!(source.as_ref(), BlError::PyError(_))
                ),
                "failed packing preserves partial-mutation and Python error details: {error:?}"
            );
        });
    }
}
