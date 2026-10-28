//! Thread-safety enforcement for the `bpy` interpreter.
use std::sync::OnceLock;
use std::thread::ThreadId;

/// Static that indicates the thread in which the Python API of Blender is instantiated.
static BPY_THREAD_ID: OnceLock<ThreadId> = OnceLock::new();

/// Returns the thread reserved as the process owner for safe Blender access.
///
/// Returns `None` before a session claims the process owner. This query does not prove that Python
/// or Blender has been initialized or activated.
#[must_use]
pub fn bpy_thread_id() -> Option<ThreadId> {
    BPY_THREAD_ID.get().copied()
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
pub(crate) fn claim_owner() -> crate::foundation::result::Result<ThreadId> {
    claim_owner_for(&BPY_THREAD_ID, std::thread::current().id())
}

fn claim_owner_for(
    owner: &OnceLock<ThreadId>,
    current_thread_id: ThreadId,
) -> crate::foundation::result::Result<ThreadId> {
    let _ = owner.set(current_thread_id);
    let registered_thread_id = *owner
        .get()
        .expect("setting the owner initializes the process owner");
    if registered_thread_id != current_thread_id {
        return Err(crate::foundation::error::BlError::ValueError(
            "Cannot use the Python API of Blender from a thread other than its owner.".to_string(),
        ));
    }

    Ok(current_thread_id)
}

/// Checks a known owner without touching Python or Blender.
pub(crate) fn ensure_current_thread(owner: ThreadId) -> crate::foundation::result::Result<()> {
    let current_thread_id = std::thread::current().id();
    if current_thread_id != owner {
        return Err(crate::foundation::error::BlError::ValueError(
            "Cannot use the Python API of Blender from a thread other than its owner.".to_string(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::Barrier;

    #[test]
    fn guard_binds_to_first_thread_and_rejects_others() {
        // First call binds the current thread and succeeds.
        let owner = claim_owner().expect("current thread should claim the owner");
        assert_eq!(owner, std::thread::current().id());
        // Same thread stays safe and idempotent.
        assert!(is_current_thread_bpy_safe(), "owner thread should be safe");
        assert!(
            claim_owner().is_ok(),
            "owner thread should claim idempotently"
        );

        // A different thread is rejected.
        let handle = std::thread::spawn(move || {
            (
                is_current_thread_bpy_safe(),
                claim_owner(),
                ensure_current_thread(owner),
            )
        });
        let (safe_on_other, result_on_other, explicit_result_on_other) = handle.join().expect(
            "cross-thread rejection worker should return its safety and owner-check results",
        );
        assert!(!safe_on_other, "non-owner thread should be reported unsafe");
        assert!(
            matches!(
                result_on_other,
                Err(crate::foundation::error::BlError::ValueError(_))
            ),
            "claim_owner should reject a non-owner thread"
        );
        assert!(
            matches!(
                explicit_result_on_other,
                Err(crate::foundation::error::BlError::ValueError(_))
            ),
            "ensure_current_thread should reject a non-owner thread"
        );
    }

    #[test]
    fn concurrent_first_claim_keeps_one_owner() {
        let owner = Arc::new(OnceLock::new());
        let start = Arc::new(Barrier::new(3));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let owner = Arc::clone(&owner);
                let start = Arc::clone(&start);
                std::thread::spawn(move || {
                    let current_thread_id = std::thread::current().id();
                    start.wait();
                    (
                        current_thread_id,
                        claim_owner_for(&owner, current_thread_id),
                    )
                })
            })
            .collect();

        start.wait();
        let claims: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().expect("claiming thread should not panic"))
            .collect();
        let successful_claims: Vec<_> = claims
            .iter()
            .filter_map(|(thread_id, result)| result.is_ok().then_some(*thread_id))
            .collect();

        assert_eq!(successful_claims.len(), 1);
        assert_eq!(owner.get(), successful_claims.first());
        for (thread_id, result) in claims {
            if thread_id == successful_claims[0] {
                assert_eq!(result.expect("first claim should succeed"), thread_id);
            } else {
                assert!(matches!(
                    result,
                    Err(crate::foundation::error::BlError::ValueError(message))
                        if message == "Cannot use the Python API of Blender from a thread other than its owner."
                ));
            }
        }
    }
}
