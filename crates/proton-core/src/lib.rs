//! Backend-independent render graph and chunk meshing primitives.
#![forbid(unsafe_code)]

pub mod culling;
pub mod mesh;
pub mod worker;
pub mod world;

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_GRAPH_ID: AtomicU64 = AtomicU64::new(1);

/// A pass handle scoped to the graph that created it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct PassId { graph: u64, index: usize }

/// A logical graph resource, not a GPU allocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ResourceId { graph: u64, index: usize }

/// Access to the entire resource. Subresource accesses are not modeled yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access { Read, Write, ReadWrite }

#[derive(Debug, PartialEq, Eq)]
pub enum GraphError {
    UnknownPass,
    UnknownResource,
    DuplicateAccess,
    ReadBeforeWrite { pass: String, resource: String },
    Cycle,
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownPass => write!(f, "pass does not exist in this graph"),
            Self::UnknownResource => write!(f, "resource does not exist in this graph"),
            Self::DuplicateAccess => write!(f, "pass already declares access to resource"),
            Self::ReadBeforeWrite { pass, resource } => write!(f, "pass {pass} reads uninitialized resource {resource}"),
            Self::Cycle => write!(f, "render graph contains a dependency cycle"),
        }
    }
}
impl std::error::Error for GraphError {}

type PassCallback<C, E> = dyn FnMut(&mut C) -> Result<(), E>;
struct Pass<C, E> {
    name: String,
    dependencies: Vec<PassId>,
    accesses: Vec<(ResourceId, Access)>,
    execute: Box<PassCallback<C, E>>,
}
struct Resource { name: String, imported: bool }

/// Serial graph with explicit edges plus resource hazards inferred in pass
/// insertion order. Imported resources are initialized by the caller each frame.
/// The graph does not allocate GPU resources or emit GPU synchronization.
pub struct RenderGraph<C, E> {
    id: u64,
    passes: Vec<Pass<C, E>>,
    resources: Vec<Resource>,
}

impl<C, E> Default for RenderGraph<C, E> {
    fn default() -> Self {
        let id = NEXT_GRAPH_ID.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .expect("render graph identity space exhausted");
        Self { id, passes: Vec::new(), resources: Vec::new() }
    }
}

impl<C, E> RenderGraph<C, E> {
    pub fn new() -> Self { Self::default() }

    /// Register a logical resource. Set `imported` only if it is initialized
    /// externally before each execution; otherwise its first use must be Write.
    pub fn add_resource(&mut self, name: impl Into<String>, imported: bool) -> ResourceId {
        let id = ResourceId { graph: self.id, index: self.resources.len() };
        self.resources.push(Resource { name: name.into(), imported });
        id
    }

    pub fn add_pass(&mut self, name: impl Into<String>, execute: impl FnMut(&mut C) -> Result<(), E> + 'static) -> PassId {
        let id = PassId { graph: self.id, index: self.passes.len() };
        self.passes.push(Pass { name: name.into(), dependencies: Vec::new(), accesses: Vec::new(), execute: Box::new(execute) });
        id
    }

    /// Declare one whole-resource access per pass. Use ReadWrite for both.
    pub fn access(&mut self, pass: PassId, resource: ResourceId, access: Access) -> Result<(), GraphError> {
        if pass.graph != self.id || pass.index >= self.passes.len() { return Err(GraphError::UnknownPass); }
        if resource.graph != self.id || resource.index >= self.resources.len() { return Err(GraphError::UnknownResource); }
        let accesses = &mut self.passes[pass.index].accesses;
        if accesses.iter().any(|(id, _)| *id == resource) { return Err(GraphError::DuplicateAccess); }
        accesses.push((resource, access));
        Ok(())
    }

    /// `pass` runs after `dependency`; repeated edges are ignored.
    pub fn add_dependency(&mut self, pass: PassId, dependency: PassId) -> Result<(), GraphError> {
        if pass.graph != self.id || dependency.graph != self.id || pass.index >= self.passes.len() || dependency.index >= self.passes.len() { return Err(GraphError::UnknownPass); }
        let deps = &mut self.passes[pass.index].dependencies;
        if !deps.contains(&dependency) { deps.push(dependency); }
        Ok(())
    }

    /// Validate all resource reads and produce a deterministic topological order.
    /// Hazards follow insertion order even if explicit edges request another order.
    pub fn compile(&self) -> Result<Vec<PassId>, GraphError> {
        let mut edges = vec![Vec::new(); self.passes.len()];
        let mut indegree = vec![0; self.passes.len()];
        let mut add_edge = |from: usize, to: usize| {
            if !edges[from].contains(&to) { edges[from].push(to); indegree[to] += 1; }
        };
        for (i, pass) in self.passes.iter().enumerate() {
            for dep in &pass.dependencies { add_edge(dep.index, i); }
        }
        for (r, resource) in self.resources.iter().enumerate() {
            let mut initialized = resource.imported;
            let mut writer = None;
            let mut readers = Vec::new();
            for (i, pass) in self.passes.iter().enumerate() {
                let Some((_, access)) = pass.accesses.iter().find(|(id, _)| id.index == r) else { continue };
                if *access != Access::Write && !initialized {
                    return Err(GraphError::ReadBeforeWrite { pass: pass.name.clone(), resource: resource.name.clone() });
                }
                if let Some(previous) = writer { add_edge(previous, i); }
                if *access == Access::Read {
                    readers.push(i);
                } else {
                    for reader in readers.drain(..) { add_edge(reader, i); }
                    writer = Some(i);
                    initialized = true;
                }
            }
        }
        let mut ready: VecDeque<usize> = indegree.iter().enumerate().filter_map(|(i, &n)| (n == 0).then_some(i)).collect();
        let mut order = Vec::with_capacity(self.passes.len());
        while let Some(index) = ready.pop_front() {
            order.push(PassId { graph: self.id, index });
            for &next in &edges[index] {
                indegree[next] -= 1;
                if indegree[next] == 0 { ready.push_back(next); }
            }
        }
        if order.len() != self.passes.len() { return Err(GraphError::Cycle); }
        Ok(order)
    }

    /// Validate before executing serially; stop at the first pass error.
    pub fn execute(&mut self, context: &mut C) -> Result<(), ExecuteError<E>> {
        let order = self.compile().map_err(ExecuteError::Graph)?;
        for id in order {
            let pass = &mut self.passes[id.index];
            (pass.execute)(context).map_err(|source| ExecuteError::Pass { name: pass.name.clone(), source })?;
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ExecuteError<E> { Graph(GraphError), Pass { name: String, source: E } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graph_schedules_hazards_and_rejects_reverse_edge() {
        let mut g = RenderGraph::<Vec<&str>, ()>::new();
        let r = g.add_resource("color", false);
        let a = g.add_pass("write", |v| { v.push("write"); Ok(()) });
        let b = g.add_pass("read", |v| { v.push("read"); Ok(()) });
        let c = g.add_pass("overwrite", |v| { v.push("overwrite"); Ok(()) });
        g.access(a, r, Access::Write).unwrap();
        g.access(b, r, Access::Read).unwrap();
        g.access(c, r, Access::ReadWrite).unwrap();
        let mut out = Vec::new(); g.execute(&mut out).unwrap();
        assert_eq!(out, ["write", "read", "overwrite"]);
        g.add_dependency(a, c).unwrap();
        assert_eq!(g.compile(), Err(GraphError::Cycle));
    }
    #[test]
    fn reads_require_initialization_and_validation_precedes_execution() {
        let mut g = RenderGraph::<usize, ()>::new();
        let r = g.add_resource("depth", false);
        let p = g.add_pass("read", |v| { *v += 1; Ok(()) });
        g.access(p, r, Access::ReadWrite).unwrap();
        let mut out = 0;
        assert!(matches!(g.execute(&mut out), Err(ExecuteError::Graph(GraphError::ReadBeforeWrite { .. }))));
        assert_eq!(out, 0);
    }
    #[test]
    fn imported_and_foreign_handles_and_duplicates() {
        let mut a = RenderGraph::<(), ()>::new();
        let mut b = RenderGraph::<(), ()>::new();
        let r = a.add_resource("external", true);
        let p = a.add_pass("read", |_| Ok(()));
        let foreign = b.add_pass("other", |_| Ok(()));
        assert_eq!(a.add_dependency(p, foreign), Err(GraphError::UnknownPass));
        assert_eq!(b.access(foreign, r, Access::Read), Err(GraphError::UnknownResource));
        a.access(p, r, Access::Read).unwrap();
        assert_eq!(a.access(p, r, Access::Write), Err(GraphError::DuplicateAccess));
        assert!(a.compile().is_ok());
    }
    #[test]
    fn failed_pass_stops_execution() {
        let mut g = RenderGraph::<usize, &str>::new();
        g.add_pass("fail", |_| Err("oops"));
        g.add_pass("never", |v| { *v += 1; Ok(()) });
        let mut v = 0;
        assert_eq!(g.execute(&mut v), Err(ExecuteError::Pass { name: "fail".into(), source: "oops" }));
        assert_eq!(v, 0);
    }
}
