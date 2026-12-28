use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::host::__ts_aot_throw;

type Entry = (Rc<()>, Rc<()>);

pub struct WeakSetHandle {
    entries: Rc<RefCell<HashMap<usize, Entry>>>,
    identity: Rc<()>,
}

impl Clone for WeakSetHandle {
    fn clone(&self) -> Self {
        Self {
            entries: Rc::clone(&self.entries),
            identity: Rc::clone(&self.identity),
        }
    }
}

impl Default for WeakSetHandle {
    fn default() -> Self {
        Self {
            entries: Rc::new(RefCell::new(HashMap::new())),
            identity: Rc::new(()),
        }
    }
}

impl WeakSetHandle {
    #[must_use]
    pub fn identity(&self) -> *const () {
        Rc::as_ptr(&self.identity).cast::<()>()
    }

    #[must_use]
    pub fn identity_token(&self) -> Rc<()> {
        Rc::clone(&self.identity)
    }
}

pub enum WeakSetKey {
    Object {
        liveness: Rc<()>,
        key: *const (),
        owner: Rc<()>,
    },
    Primitive,
}

fn object_key(key: WeakSetKey) -> Option<(usize, Rc<()>, Rc<()>)> {
    match key {
        WeakSetKey::Object {
            liveness,
            key,
            owner,
        } => Some((key as usize, liveness, owner)),
        WeakSetKey::Primitive => None,
    }
}

#[must_use]
pub fn __ts_aot_weak_set_new() -> WeakSetHandle {
    WeakSetHandle::default()
}

#[must_use]
pub fn __ts_aot_weak_set_add(handle: &WeakSetHandle, key: WeakSetKey) -> i64 {
    let Some((key, liveness, owner)) = object_key(key) else {
        __ts_aot_throw("TypeError: Invalid value used in weak set".to_string())
    };
    handle.entries.borrow_mut().insert(key, (liveness, owner));
    1
}

#[must_use]
pub fn __ts_aot_weak_set_has(handle: &WeakSetHandle, key: WeakSetKey) -> i64 {
    let Some((key, _liveness, _owner)) = object_key(key) else {
        return 0;
    };
    i64::from(handle.entries.borrow().contains_key(&key))
}

#[must_use]
pub fn __ts_aot_weak_set_delete(handle: &WeakSetHandle, key: WeakSetKey) -> i64 {
    let Some((key, _liveness, _owner)) = object_key(key) else {
        return 0;
    };
    i64::from(handle.entries.borrow_mut().remove(&key).is_some())
}
