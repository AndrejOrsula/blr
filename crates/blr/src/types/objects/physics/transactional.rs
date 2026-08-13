//! Shared transaction shapes for newly-created and pre-existing physics resources.

use crate::{result::Result, utils::transaction::RollbackRunner};

pub(super) fn configure_created<'a, T, R, Create, CloneResource, Remove, Configure>(
    operation: &'static str,
    create: Create,
    clone_resource: CloneResource,
    remove: Remove,
    configure: Configure,
) -> Result<(T, R)>
where
    T: 'a,
    Create: FnOnce(&mut RollbackRunner<'a>) -> Result<T>,
    CloneResource: FnOnce(&T) -> T,
    Remove: FnOnce(T) -> Result<()> + 'a,
    Configure: FnOnce(&mut RollbackRunner<'a>, &T) -> Result<R>,
{
    crate::utils::transaction::run(operation, |runner| {
        let resource = create(runner)?;
        let rollback_resource = clone_resource(&resource);
        runner.register_rollback(move || remove(rollback_resource));
        let configured = configure(runner, &resource)?;
        Ok((resource, configured))
    })
}

pub(super) fn configure_existing<'a, T, Restore, Configure>(
    operation: &'static str,
    restore: Restore,
    configure: Configure,
) -> Result<T>
where
    Restore: FnOnce() -> Result<()> + 'a,
    Configure: FnOnce(&mut RollbackRunner<'a>) -> Result<T>,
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
    use std::{cell::RefCell, rc::Rc};

    use crate::error::BlError;

    use super::*;

    #[derive(Clone, Default, Debug, PartialEq, Eq)]
    struct State {
        resource: bool,
        settings: Vec<usize>,
        rollback_order: Vec<&'static str>,
    }

    fn mutation(
        state: &Rc<RefCell<State>>,
        attempt: &Rc<RefCell<usize>>,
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
                move |_| {
                    let mut state = remove_state.borrow_mut();
                    state.rollback_order.push("resource");
                    state.resource = false;
                    state.settings.clear();
                    Ok(())
                },
                move |runner, _| {
                    for value in 0..3 {
                        runner.non_restorable_step(|| {
                            mutation(&configure_state, &configure_attempt, fail_at, value)
                        })?;
                    }
                    Ok(())
                },
            );
            assert!(result.is_err());
            assert_eq!(
                *state.borrow(),
                State {
                    rollback_order: vec!["resource"],
                    ..State::default()
                }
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
            assert!(result.is_err());
            let mut expected = before.clone();
            expected.rollback_order.push("restore");
            assert_eq!(*state.borrow(), expected);
        }
    }
}
