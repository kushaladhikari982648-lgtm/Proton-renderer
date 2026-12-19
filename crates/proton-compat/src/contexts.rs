//! Explicit context ownership for experimental legacy state.
//!
//! This registry is a Rust prototype. It is not connected to EGL or any launcher.
//! The opt-in legacy FFI uses it only when explicitly bound by a host. An
//! embedding host must tie creation/destruction to real EGL context lifetime,
//! including external destruction and context loss.
use crate::immediate::Recorder;
use std::{collections::HashMap, marker::PhantomData, rc::Rc, sync::{Arc, Mutex}, thread::{self, ThreadId}};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContextId(u64);
#[cfg(feature = "experimental-legacy-ffi")]
impl ContextId {
    pub(crate) fn from_raw(id: u64) -> Self { Self(id) }
    pub(crate) fn raw(self) -> u64 { self.0 }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextError { NotFound, AlreadyBound, ThreadAlreadyBound, IdExhausted, OutOfMemory, Poisoned }
struct Entry { owner: Option<ThreadId>, recorder: Recorder }
struct Inner { next: u64, contexts: HashMap<ContextId, Entry>, owners: HashMap<ThreadId, ContextId> }

/// Owns independent state for each explicitly registered context.
#[derive(Clone)]
pub struct ContextRegistry { inner: Arc<Mutex<Inner>> }
impl Default for ContextRegistry { fn default() -> Self { Self::new() } }
impl ContextRegistry {
    pub fn new() -> Self { Self { inner: Arc::new(Mutex::new(Inner { next: 1, contexts: HashMap::new(), owners: HashMap::new() })) } }
    pub fn create(&self, max_vertices: usize) -> Result<ContextId, ContextError> {
        let mut state = self.inner.lock().map_err(|_| ContextError::Poisoned)?;
        let id = ContextId(state.next);
        let next = state.next.checked_add(1).ok_or(ContextError::IdExhausted)?;
        state.contexts.try_reserve(1).map_err(|_| ContextError::OutOfMemory)?;
        state.contexts.insert(id, Entry { owner: None, recorder: Recorder::new(max_vertices) });
        state.next = next;
        Ok(id)
    }
    pub fn destroy(&self, id: ContextId) -> Result<(), ContextError> {
        let mut state = self.inner.lock().map_err(|_| ContextError::Poisoned)?;
        match state.contexts.get(&id) {
            None => return Err(ContextError::NotFound),
            Some(e) if e.owner.is_some() => return Err(ContextError::AlreadyBound),
            _ => {}
        }
        state.contexts.remove(&id);
        Ok(())
    }
    /// Within this registry, bind only one context per thread and at most one
    /// thread per context. Hosts using multiple registries must enforce any
    /// process-wide or platform-specific current-context rules themselves.
    /// Dropping the returned !Send guard releases it on the binding thread.
    pub fn bind(&self, id: ContextId) -> Result<CurrentContext, ContextError> {
        let mut state = self.inner.lock().map_err(|_| ContextError::Poisoned)?;
        let owner = thread::current().id();
        if state.owners.contains_key(&owner) { return Err(ContextError::ThreadAlreadyBound); }
        match state.contexts.get(&id) {
            None => return Err(ContextError::NotFound),
            Some(e) if e.owner.is_some() => return Err(ContextError::AlreadyBound),
            _ => {}
        }
        state.owners.try_reserve(1).map_err(|_| ContextError::OutOfMemory)?;
        state.contexts.get_mut(&id).expect("entry checked while locked").owner = Some(owner);
        state.owners.insert(owner, id);
        Ok(CurrentContext { registry: self.clone(), id, owner, not_send: PhantomData })
    }
}

/// Scoped ownership of one context. It is deliberately neither Send nor Sync.
pub struct CurrentContext { registry: ContextRegistry, id: ContextId, owner: ThreadId, not_send: PhantomData<Rc<()>> }
impl CurrentContext {
    /// Access this context's recorder. The callback must not re-enter this
    /// registry; it runs under its lock. A panic poisons the registry and later
    /// operations fail closed rather than exposing potentially inconsistent state.
    pub fn with_recorder<T>(&self, f: impl FnOnce(&mut Recorder) -> T) -> Result<T, ContextError> {
        let mut state = self.registry.inner.lock().map_err(|_| ContextError::Poisoned)?;
        let entry = state.contexts.get_mut(&self.id).ok_or(ContextError::NotFound)?;
        if entry.owner != Some(self.owner) { return Err(ContextError::NotFound); }
        Ok(f(&mut entry.recorder))
    }
}
impl Drop for CurrentContext {
    fn drop(&mut self) {
        // If a callback panicked, state is already poisoned; recover the lock
        // only to clear ownership. Public operations still fail closed.
        let mut state = self.registry.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.contexts.get_mut(&self.id) {
            if entry.owner == Some(self.owner) { entry.owner = None; }
        }
        if state.owners.get(&self.owner) == Some(&self.id) { state.owners.remove(&self.owner); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{immediate::{Mode, MatrixMode}, matrix::Matrix};
    #[test]
    fn independent_lifetimes_binding_and_state() {
        let registry = ContextRegistry::new();
        let a=registry.create(10).unwrap(); let b=registry.create(10).unwrap();
        let current=registry.bind(a).unwrap();
        assert!(matches!(registry.bind(b), Err(ContextError::ThreadAlreadyBound)));
        assert_eq!(registry.destroy(a), Err(ContextError::AlreadyBound));
        current.with_recorder(|r| { r.matrix_mode(MatrixMode::Projection).unwrap(); r.load_matrix(Matrix::scale(2.,2.,2.)).unwrap(); }).unwrap();
        let other = registry.clone();
        let error = std::thread::spawn(move || matches!(other.bind(a), Err(ContextError::AlreadyBound))).join().unwrap();
        assert!(error);
        drop(current);
        let b_current = registry.bind(b).unwrap();
        assert_eq!(b_current.with_recorder(|r| r.current_matrix()).unwrap(), Matrix::IDENTITY);
        drop(b_current);
        let a_current = registry.bind(a).unwrap();
        assert_eq!(a_current.with_recorder(|r| r.current_matrix()).unwrap(), Matrix::scale(2.,2.,2.));
        a_current.with_recorder(|r| { r.begin(Mode::Points).unwrap(); r.vertex([1.,0.,0.,1.]).unwrap(); assert_eq!(r.end().unwrap().vertices[0].position, [2.,0.,0.,1.]); }).unwrap();
        drop(a_current);
        registry.destroy(a).unwrap();
        assert!(matches!(registry.bind(a), Err(ContextError::NotFound)));
        assert_ne!(registry.create(10).unwrap(), a); // no stale ID reuse
    }
    #[test]
    fn can_move_context_between_threads_after_release() {
        let registry=ContextRegistry::new(); let id=registry.create(10).unwrap();
        { let c=registry.bind(id).unwrap(); c.with_recorder(|r| r.color([0.,1.,0.,1.])).unwrap(); }
        let other=registry.clone();
        std::thread::spawn(move || { let c=other.bind(id).unwrap(); c.with_recorder(|r| { r.begin(Mode::Points).unwrap(); r.vertex([0.,0.,0.,1.]).unwrap(); assert_eq!(r.end().unwrap().vertices[0].color,[0.,1.,0.,1.]); }).unwrap(); }).join().unwrap();
        registry.destroy(id).unwrap();
    }
}
