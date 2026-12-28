use std::rc::Rc;

use crate::host::__ts_aot_throw;

pub struct WeakRefHandle<T> {
    target: Rc<T>,
    identity: Rc<()>,
}

impl<T> Clone for WeakRefHandle<T> {
    fn clone(&self) -> Self {
        Self {
            target: Rc::clone(&self.target),
            identity: Rc::clone(&self.identity),
        }
    }
}

impl<T: Default> Default for WeakRefHandle<T> {
    fn default() -> Self {
        Self {
            target: Rc::new(T::default()),
            identity: Rc::new(()),
        }
    }
}

impl<T> WeakRefHandle<T> {
    #[must_use]
    pub fn identity(&self) -> *const () {
        Rc::as_ptr(&self.identity).cast::<()>()
    }

    #[must_use]
    pub fn identity_token(&self) -> Rc<()> {
        Rc::clone(&self.identity)
    }
}

pub enum WeakRefTarget<T> {
    Object(T),
    Primitive,
}

#[must_use]
pub fn __ts_aot_weak_ref_new<T>(target: WeakRefTarget<T>) -> WeakRefHandle<T> {
    match target {
        WeakRefTarget::Object(value) => WeakRefHandle {
            target: Rc::new(value),
            identity: Rc::new(()),
        },
        WeakRefTarget::Primitive => {
            __ts_aot_throw("TypeError: WeakRef: invalid target".to_string())
        }
    }
}

#[must_use]
pub fn __ts_aot_weak_ref_deref<T: Clone>(handle: &WeakRefHandle<T>) -> T {
    T::clone(Rc::as_ref(&handle.target))
}
