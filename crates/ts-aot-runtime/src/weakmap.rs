use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

type Entry<V> = (Rc<()>, Rc<()>, V);

pub struct WeakMapHandle<V> {
    entries: Rc<RefCell<HashMap<usize, Entry<V>>>>,
    identity: Rc<()>,
}

impl<V> Clone for WeakMapHandle<V> {
    fn clone(&self) -> Self {
        Self {
            entries: Rc::clone(&self.entries),
            identity: Rc::clone(&self.identity),
        }
    }
}

impl<V> Default for WeakMapHandle<V> {
    fn default() -> Self {
        Self {
            entries: Rc::new(RefCell::new(HashMap::new())),
            identity: Rc::new(()),
        }
    }
}

impl<V> WeakMapHandle<V> {
    #[must_use]
    pub fn identity(&self) -> *const () {
        Rc::as_ptr(&self.identity).cast::<()>()
    }

    #[must_use]
    pub fn identity_token(&self) -> Rc<()> {
        Rc::clone(&self.identity)
    }
}

#[must_use]
pub fn __ts_aot_weak_map_new<V>() -> WeakMapHandle<V> {
    WeakMapHandle::default()
}

pub fn __ts_aot_weak_map_set<V>(
    handle: &WeakMapHandle<V>,
    liveness: &Rc<()>,
    key: *const (),
    value: V,
    owner: &Rc<()>,
) -> i64 {
    handle
        .entries
        .borrow_mut()
        .insert(key as usize, (Rc::clone(liveness), Rc::clone(owner), value));
    1
}

#[must_use]
pub fn __ts_aot_weak_map_get<V: Clone>(
    handle: &WeakMapHandle<V>,
    _liveness: &Rc<()>,
    key: *const (),
) -> Option<V> {
    handle
        .entries
        .borrow()
        .get(&(key as usize))
        .map(|(_, _, v)| v.clone())
}

#[must_use]
pub fn __ts_aot_weak_map_has<V>(
    handle: &WeakMapHandle<V>,
    _liveness: &Rc<()>,
    key: *const (),
) -> i64 {
    i64::from(handle.entries.borrow().contains_key(&(key as usize)))
}

#[must_use]
pub fn __ts_aot_weak_map_delete<V>(
    handle: &WeakMapHandle<V>,
    _liveness: &Rc<()>,
    key: *const (),
) -> i64 {
    i64::from(
        handle
            .entries
            .borrow_mut()
            .remove(&(key as usize))
            .is_some(),
    )
}

pub fn __ts_aot_weak_map_clear<V>(handle: &WeakMapHandle<V>) {
    handle.entries.borrow_mut().clear();
}
