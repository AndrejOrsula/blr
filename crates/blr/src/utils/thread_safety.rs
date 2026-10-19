//! Thread-safety enforcement for the `bpy` interpreter.
use std::{sync::Mutex, thread::ThreadId};

/// Static that indicates the thread in which the Python API of Blender is instantiated.
static BPY_THREAD_ID: Mutex<Option<ThreadId>> = Mutex::new(None);

fn owner_guard() -> std::sync::MutexGuard<'static, Option<ThreadId>> {
    // A poisoned owner mutex must not make the next runtime call panic. The owner value is
    // process-lifetime state, so recovering the guard is safe and deliberately does not clear it.
    match BPY_THREAD_ID.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Returns the thread reserved as the process owner for safe Blender access.
///
/// Returns `None` before a session claims the process owner. This query does not prove that Python
/// or Blender has been initialized or activated.
#[must_use]
pub fn bpy_thread_id() -> Option<ThreadId> {
    *owner_guard()
}

/// Returns whether the current thread matches the reserved process owner, or no owner is reserved.
///
/// This compatibility query does not prove that Python or Blender has been initialized or
/// activated. Safe calls must use owner-checked [`crate::runtime::SessionAccess`].
#[must_use]
pub fn is_current_thread_bpy_safe() -> bool {
    bpy_thread_id().is_none_or(|bpy_thread_id| std::thread::current().id() == bpy_thread_id)
}

/// Claims the process-lifetime Blender owner thread, or checks that it is unchanged.
pub(crate) fn claim_owner() -> crate::result::Result<ThreadId> {
    let current_thread_id = std::thread::current().id();
    let mut owner = owner_guard();
    match *owner {
        Some(registered_thread_id) => {
            if registered_thread_id != current_thread_id {
                return Err(crate::error::BlError::ValueError(
                    "Cannot use the Python API of Blender from a thread other than its owner."
                        .to_string(),
                ));
            }
        }
        None => {
            *owner = Some(current_thread_id);
        }
    }

    Ok(current_thread_id)
}

/// Checks a known owner without touching Python or Blender.
pub(crate) fn ensure_current_thread(owner: ThreadId) -> crate::result::Result<()> {
    let current_thread_id = std::thread::current().id();
    if current_thread_id != owner {
        return Err(crate::error::BlError::ValueError(
            "Cannot use the Python API of Blender from a thread other than its owner.".to_string(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_binds_to_first_thread_and_rejects_others() {
        // First call binds the current thread and succeeds.
        let owner = claim_owner().expect("current thread should claim the owner");
        assert_eq!(owner, std::thread::current().id());
        // Same thread stays safe and idempotent.
        assert!(is_current_thread_bpy_safe());
        assert!(claim_owner().is_ok());

        // A different thread is rejected.
        let handle = std::thread::spawn(move || {
            (
                is_current_thread_bpy_safe(),
                claim_owner(),
                ensure_current_thread(owner),
            )
        });
        let (safe_on_other, result_on_other, explicit_result_on_other) = handle.join().unwrap();
        assert!(!safe_on_other);
        assert!(matches!(
            result_on_other,
            Err(crate::error::BlError::ValueError(_))
        ));
        assert!(matches!(
            explicit_result_on_other,
            Err(crate::error::BlError::ValueError(_))
        ));
    }
}
