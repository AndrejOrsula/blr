//! Runtime proof that `.blend` library loads convert caller-supplied names before the project's
//! document check.
//!
//! A user `AsRef<str>` implementation is ordinary Rust code and may create or load another project.
//! Converting it inside the entered load body would append into the replacement document before
//! the stale-document check. This live test makes the conversion replace the document and proves
//! that the old project fails with [`BlError::StaleDocument`] while the replacement receives nothing.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded
//! `bpy`; run `bash scripts/run_live_tests.sh --only library_reentrant_names` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::{BlResult, BlendProject, BlenderSession};
    use blr::{BlError, Object};
    use pyo3::types::PyAnyMethods;
    use pyo3::{Python, intern};
    use std::cell::{Cell, RefCell};

    /// A name conversion that replaces the current document before returning the name.
    struct ReentrantName<'session> {
        session: &'session BlenderSession,
        name: String,
        conversions: Cell<usize>,
        replacement: RefCell<Option<BlResult<BlendProject>>>,
    }

    impl AsRef<str> for ReentrantName<'_> {
        fn as_ref(&self) -> &str {
            self.conversions.set(self.conversions.get() + 1);
            let replacement = BlendProject::empty(self.session);
            self.replacement.borrow_mut().get_or_insert(replacement);
            &self.name
        }
    }

    fn object_named(py: Python<'_>, name: &str) -> BlResult<bool> {
        Ok(!py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "get"), (name,))?
            .is_none())
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn reentrant_name_conversion_cannot_append_into_the_replacement_document() -> BlResult<()> {
        use blr::ObjectExt;
        use blr::prelude::PyObjectBase;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let dir = tempfile::tempdir()?;
            let src = dir.path().join("reentrant-assets.blend");
            let session = BlenderSession::from_attached(py)?;
            {
                let access = session.access(py)?;
                let project = BlendProject::empty(&session)?;
                let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
                object.bind(py).setattr(intern!(py, "name"), "Chair")?;
                project.save(&src)?;
            }

            let project = BlendProject::empty(&session)?;
            assert!(!object_named(py, "Chair")?, "the factory document is empty");
            let name = ReentrantName {
                session: &session,
                name: String::from("Chair"),
                conversions: Cell::new(0),
                replacement: RefCell::new(None),
            };

            let result = project.append_objects(&src, &[&name]);

            assert_eq!(name.conversions.get(), 1, "each name converts exactly once");
            let replacement = name
                .replacement
                .take()
                .expect("the conversion created a project")?;
            assert!(
                !object_named(py, "Chair")?,
                "the stale project appended into the document its name conversion created"
            );
            assert!(
                matches!(&result, Err(BlError::StaleDocument { .. })),
                "expected StaleDocument, got {:?}",
                result.as_ref().map(Vec::len)
            );

            // The replacement owns the current document and can perform the same load.
            let appended = replacement.append_objects(&src, &["Chair"])?;
            assert_eq!(appended.len(), 1);
            assert!(
                object_named(py, "Chair")?,
                "the replacement project appended the object"
            );
            Ok(())
        })
    }
}
