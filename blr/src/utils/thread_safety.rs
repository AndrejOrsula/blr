//! Thread-safety enforcement for the `bpy` interpreter.
use std::sync::Mutex;

/// Static that indicates the thread in which the Python API of Blender is instantiated.
static BPY_THREAD_ID: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);

/// Returns the thread in which the Python API of Blender is instantiated.
/// Returns `None` if the Python API of Blender has not been instantiated yet.
pub fn bpy_thread_id() -> Option<std::thread::ThreadId> {
    *BPY_THREAD_ID.lock().unwrap()
}

/// Returns true if the current thread is the thread in which the Python API of Blender is instantiated
/// or if the Python API of Blender has not been instantiated yet.
/// Returns false otherwise if called from a different thread.
#[must_use]
pub fn is_current_thread_bpy_safe() -> bool {
    bpy_thread_id().is_none_or(|bpy_thread_id| std::thread::current().id() == bpy_thread_id)
}

/// Ensures the Python API of Blender is only ever instantiated from a single thread.
pub(crate) fn ensure_thread_safety() -> crate::result::Result<()> {
    let mut bpy_thread_id = BPY_THREAD_ID.lock().unwrap();
    match *bpy_thread_id {
        Some(current_thread_id) => {
            if current_thread_id != std::thread::current().id() {
                return Err(crate::error::BlError::ValueError(
                    "Cannot re-instantiate the Python API of Blender in a new thread after it has been \
                     instantiated in a different thread."
                        .to_string(),
                ));
            }
        }
        None => {
            *bpy_thread_id = Some(std::thread::current().id());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_binds_to_first_thread_and_rejects_others() {
        // First call binds the current thread and succeeds.
        assert!(ensure_thread_safety().is_ok());
        // Same thread stays safe and idempotent.
        assert!(is_current_thread_bpy_safe());
        assert!(ensure_thread_safety().is_ok());

        // A different thread is rejected.
        let handle = std::thread::spawn(|| (is_current_thread_bpy_safe(), ensure_thread_safety()));
        let (safe_on_other, result_on_other) = handle.join().unwrap();
        assert!(!safe_on_other);
        assert!(matches!(
            result_on_other,
            Err(crate::error::BlError::ValueError(_))
        ));
    }
}
