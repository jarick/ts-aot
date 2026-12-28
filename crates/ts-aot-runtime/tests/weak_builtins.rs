use std::rc::Rc;

use ts_aot_runtime::{
    __ts_aot_weak_ref_deref, __ts_aot_weak_ref_new, __ts_aot_weak_set_add,
    __ts_aot_weak_set_delete, __ts_aot_weak_set_has, __ts_aot_weak_set_new, WeakRefTarget,
    WeakSetKey,
};

fn pin() -> Rc<()> {
    Rc::new(())
}

fn key_of<T>(value: &T) -> *const () {
    std::ptr::from_ref::<T>(value).cast::<()>()
}

#[test]
fn weak_set_add_has_delete_round_trip() {
    let set = __ts_aot_weak_set_new();
    let liveness = pin();
    let k = 1i64;
    let ptr = key_of(&k);
    let key = || WeakSetKey::Object {
        liveness: liveness.clone(),
        key: ptr,
        owner: liveness.clone(),
    };
    assert_eq!(__ts_aot_weak_set_add(&set, key()), 1);
    assert_eq!(__ts_aot_weak_set_has(&set, key()), 1);
    assert_eq!(__ts_aot_weak_set_delete(&set, key()), 1);
    assert_eq!(__ts_aot_weak_set_has(&set, key()), 0);
    assert_eq!(__ts_aot_weak_set_delete(&set, key()), 0);
}

#[test]
fn weak_set_keeps_entries_when_liveness_drops() {
    let set = __ts_aot_weak_set_new();
    let k = 1i64;
    let ptr = key_of(&k);
    {
        let liveness = pin();
        let key = WeakSetKey::Object {
            liveness: liveness.clone(),
            key: ptr,
            owner: liveness.clone(),
        };
        assert_eq!(__ts_aot_weak_set_add(&set, key), 1);
    }
    let liveness = pin();
    let key = WeakSetKey::Object {
        liveness: liveness.clone(),
        key: ptr,
        owner: liveness.clone(),
    };
    assert_eq!(__ts_aot_weak_set_has(&set, key), 1);
}

#[test]
fn weak_set_rejects_a_primitive_key_on_add() {
    let set = __ts_aot_weak_set_new();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        __ts_aot_weak_set_add(&set, WeakSetKey::Primitive)
    }));
    assert!(result.is_err());
}

#[test]
fn weak_set_has_and_delete_return_false_for_a_primitive_key() {
    let set = __ts_aot_weak_set_new();
    assert_eq!(__ts_aot_weak_set_has(&set, WeakSetKey::Primitive), 0);
    assert_eq!(__ts_aot_weak_set_delete(&set, WeakSetKey::Primitive), 0);
}

#[test]
fn weak_set_entry_retains_the_key_identity_token() {
    let set = __ts_aot_weak_set_new();
    let liveness = pin();
    let ptr = {
        let owner = pin();
        let ptr = Rc::as_ptr(&owner).cast::<()>();
        let _ = __ts_aot_weak_set_add(
            &set,
            WeakSetKey::Object {
                liveness: liveness.clone(),
                key: ptr,
                owner: owner.clone(),
            },
        );
        ptr
    };
    let replacement = pin();
    let replacement_ptr = Rc::as_ptr(&replacement).cast::<()>();
    assert_ne!(
        replacement_ptr, ptr,
        "a retained key identity allocation must not be recycled for a fresh key"
    );
    assert_eq!(
        __ts_aot_weak_set_has(
            &set,
            WeakSetKey::Object {
                liveness: liveness.clone(),
                key: ptr,
                owner: liveness.clone(),
            },
        ),
        1
    );
    assert_eq!(
        __ts_aot_weak_set_has(
            &set,
            WeakSetKey::Object {
                liveness: liveness.clone(),
                key: replacement_ptr,
                owner: liveness.clone(),
            },
        ),
        0
    );
}

#[test]
fn weak_ref_deref_returns_the_strong_target() {
    let handle = __ts_aot_weak_ref_new(WeakRefTarget::Object(42i64));
    let clone = handle.clone();
    assert_eq!(__ts_aot_weak_ref_deref(&handle), 42);
    assert_eq!(__ts_aot_weak_ref_deref(&clone), 42);
}

#[test]
fn weak_ref_rejects_a_primitive_target() {
    let result =
        std::panic::catch_unwind(|| __ts_aot_weak_ref_new::<i64>(WeakRefTarget::Primitive));
    assert!(result.is_err());
}
