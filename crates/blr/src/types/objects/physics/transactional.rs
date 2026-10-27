//! Shared transaction shapes for newly-created and pre-existing physics resources.

use crate::error::BlError;
use crate::result::Result;
use crate::utils::transaction::RollbackRunner;

/// Runs an already-dispatched allocation whose outcome may leave Blender's shared `Object.pd`
/// behind.
///
/// The post-attempt probe distinguishes a successful first allocation (which is irreversible
/// because Blender retains `Object.pd`) from an allocator result that did not expose `pd`. The
/// allocation call itself is still partial on every error: once the operator has been dispatched,
/// Blender may have changed state even when no pointer is observable. The supplied cleanup is
/// registered before the uncertain allocator, so callers can clear any retained role or perform
/// an exact before/after state-delta cleanup on every failure.
pub(super) fn run_first_shared_pd_allocation<'rollback, T, Allocate, Probe, Clear>(
    runner: &mut RollbackRunner<'rollback>,
    allocate: Allocate,
    probe: Probe,
    clear_role: Clear,
) -> Result<T>
where
    Allocate: FnOnce() -> Result<T>,
    Probe: FnOnce() -> Result<bool>,
    Clear: FnOnce() -> Result<()> + 'rollback,
{
    runner.register_rollback(clear_role);
    match allocate() {
        Ok(value) => match probe() {
            Ok(true) => runner.irreversible_step(|| Ok(value)),
            Ok(false) => runner.non_restorable_step(|| {
                Err(BlError::ValueError(
                    "shared Object.pd allocation was not observable after a successful dispatch"
                        .to_owned(),
                ))
            }),
            Err(error) => runner.non_restorable_step(|| Err(error)),
        },
        Err(source) => match probe() {
            Ok(_) => runner.non_restorable_step(|| Err(source)),
            Err(probe_error) => runner.non_restorable_step(|| {
                Err(BlError::PrimaryAndCleanup {
                    primary: Box::new(source),
                    cleanup: Box::new(probe_error),
                })
            }),
        },
    }
}

pub(super) fn configure_created<'rollback, T, R, Create, CloneResource, Remove, Configure>(
    operation: &'static str,
    create: Create,
    clone_resource: CloneResource,
    remove: Remove,
    configure: Configure,
) -> Result<(T, R)>
where
    T: 'rollback,
    Create: FnOnce(&mut RollbackRunner<'rollback>) -> Result<T>,
    CloneResource: FnOnce(&T) -> T,
    Remove: FnOnce(T) -> Result<()> + 'rollback,
    Configure: FnOnce(&mut RollbackRunner<'rollback>, &T) -> Result<R>,
{
    crate::utils::transaction::run(operation, |runner| {
        let resource = create(runner)?;
        let rollback_resource = clone_resource(&resource);
        runner.register_rollback(move || remove(rollback_resource));
        let configured = configure(runner, &resource)?;
        Ok((resource, configured))
    })
}

pub(super) fn configure_existing<'rollback, T, Restore, Configure>(
    operation: &'static str,
    restore: Restore,
    configure: Configure,
) -> Result<T>
where
    Restore: FnOnce() -> Result<()> + 'rollback,
    Configure: FnOnce(&mut RollbackRunner<'rollback>) -> Result<T>,
{
    crate::utils::transaction::run(operation, |runner| {
        // Descriptor errors can occur after mutation, so the exact snapshot restore is safe to
        // register before the first write.
        runner.register_rollback(restore);
        configure(runner)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[derive(Clone, Default, Debug, PartialEq, Eq)]
    struct State {
        resource: bool,
        settings: Vec<usize>,
        rollback_order: Vec<&'static str>,
    }

    fn mutation(
        state: &RefCell<State>,
        attempt: &RefCell<usize>,
        fail_at: usize,
        value: usize,
    ) -> Result<()> {
        let current = *attempt.borrow();
        *attempt.borrow_mut() += 1;
        state.borrow_mut().settings.push(value);
        if current == fail_at {
            Err(BlError::ValueError(format!("step {current} failed")))
        } else {
            Ok(())
        }
    }

    #[test]
    fn created_resource_plan_removes_at_every_configuration_failure() {
        for fail_at in 0..3 {
            let state = Rc::new(RefCell::new(State::default()));
            let attempt = Rc::new(RefCell::new(0));
            let create_state = Rc::clone(&state);
            let remove_state = Rc::clone(&state);
            let configure_state = Rc::clone(&state);
            let configure_attempt = Rc::clone(&attempt);
            let result = configure_created(
                "record physics",
                move |runner| {
                    runner.non_restorable_step(|| {
                        create_state.borrow_mut().resource = true;
                        Ok(())
                    })?;
                    Ok(())
                },
                |resource| *resource,
                move |()| {
                    let mut state = remove_state.borrow_mut();
                    state.rollback_order.push("resource");
                    state.resource = false;
                    state.settings.clear();
                    Ok(())
                },
                move |runner, ()| {
                    for value in 0..3 {
                        runner.non_restorable_step(|| {
                            mutation(&configure_state, &configure_attempt, fail_at, value)
                        })?;
                    }
                    Ok(())
                },
            );
            assert!(result.is_err(), "configuration step {fail_at} should fail");
            assert_eq!(
                *state.borrow(),
                State {
                    rollback_order: vec!["resource"],
                    ..State::default()
                },
                "created resource rollback after configuration step {fail_at}",
            );
        }
    }

    #[test]
    fn existing_resource_plan_restores_exact_snapshot() {
        for fail_at in 0..3 {
            let before = State {
                resource: true,
                settings: vec![9, 8],
                ..State::default()
            };
            let state = Rc::new(RefCell::new(before.clone()));
            let attempt = Rc::new(RefCell::new(0));
            let restore_state = Rc::clone(&state);
            let configure_state = Rc::clone(&state);
            let configure_attempt = Rc::clone(&attempt);
            let snapshot = before.clone();
            let result = configure_existing(
                "record existing physics",
                move || {
                    *restore_state.borrow_mut() = snapshot;
                    restore_state.borrow_mut().rollback_order.push("restore");
                    Ok(())
                },
                move |runner| {
                    configure_state.borrow_mut().settings.clear();
                    for value in 0..3 {
                        runner.non_restorable_step(|| {
                            mutation(&configure_state, &configure_attempt, fail_at, value)
                        })?;
                    }
                    Ok(())
                },
            );
            assert!(result.is_err(), "configuration step {fail_at} should fail");
            let mut expected = before.clone();
            expected.rollback_order.push("restore");
            assert_eq!(
                *state.borrow(),
                expected,
                "existing resource restore after configuration step {fail_at}",
            );
        }
    }

    #[test]
    fn shared_pd_success_without_post_probe_is_partial() {
        let cleaned = Rc::new(RefCell::new(false));
        let rollback = Rc::clone(&cleaned);
        let result = crate::utils::transaction::run("record shared pd", |runner| {
            run_first_shared_pd_allocation(
                runner,
                || Ok(()),
                || Ok(false),
                move || {
                    *rollback.borrow_mut() = true;
                    Ok(())
                },
            )
        });

        assert!(
            matches!(
                result,
                Err(BlError::PartialMutation {
                    operation: "record shared pd",
                    completed_steps: 0,
                    source,
                }) if matches!(&*source, BlError::ValueError(message)
                    if message == "shared Object.pd allocation was not observable after a successful dispatch")
            ),
            "successful shared Object.pd allocation without a post-probe must report partial mutation",
        );
        assert!(
            *cleaned.borrow(),
            "partial shared Object.pd allocation must run rollback cleanup",
        );
    }
}
