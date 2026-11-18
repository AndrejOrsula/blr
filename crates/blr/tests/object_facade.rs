//! Compile-only compatibility guard for the capability-split object implementation.
#![expect(
    dead_code,
    reason = "compile-only guard; its functions are never called"
)]
#![expect(
    clippy::absolute_paths,
    reason = "each bound pins one public path to the same trait or type"
)]

fn assert_root<T: blr::ObjectExt + blr::ObjectPhysicsExt>() {}

fn assert_types<T: blr::types::ObjectExt + blr::types::ObjectPhysicsExt>() {}

fn assert_module<
    T: blr::types::objects::object::ObjectExt + blr::types::objects::physics::ObjectPhysicsExt,
>() {
}

fn public_object_facades_remain_reachable() {
    assert_root::<blr::Object>();
    assert_types::<blr::types::Object>();
    assert_module::<blr::types::objects::Object>();
}
