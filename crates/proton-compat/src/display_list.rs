//! Display lists: capture desktop GL 1.x commands and replay them later.
//!
//! Real Minecraft 1.12.2 uses display lists heavily, and GLES 3 has no
//! equivalent, so the compatibility layer has to own them. A list here is an
//! ordered log of *semantic* operations rather than raw GL calls. Recording the
//! translated meaning is what makes replay work on GLES: a list that stores
//! `MulMatrix` will re-derive and re-upload the compatibility uniforms when it is
//! called, whereas a captured `glMultMatrixf` would have been a no-op on the
//! GLES side.
//!
//! This module is deliberately free of GL and of `FixedState`: it owns naming,
//! recording, and replay, and calls back through [`ListExecutor`]. A caller
//! supplies an executor that applies each operation to the state pipeline, so
//! the same list can be replayed in tests without a context.
//!
//! Semantics that match desktop GL:
//!
//! * `glGenLists(n)` hands out one contiguous block of `n` names.
//! * A name is generated before it can be compiled; `glIsList` is true only once
//!   `glEndList` has run, so a compiled *empty* list is still a list.
//! * `glCallList(0)` and calling an empty list do nothing.
//! * Creating or calling a list while it is being compiled is an error, as is
//!   calling a list from inside itself.
//!
//! Not implemented here: `glListBase`'s role in `glCallLists` name decoding
//! beyond the base offset, `GL_COMPILE_AND_EXECUTE` (the caller executes the
//! same operations itself), and the remaining `glCallLists` element types — the
//! entry point converts bytes to names before reaching [`DisplayLists::call_lists`].

use std::collections::BTreeMap;

use crate::immediate::{Batch, MatrixMode};
use crate::matrix::Matrix;

/// How deeply lists may call each other before replay is refused.
pub const MAX_NESTING: usize = 32;

/// Display-list failures, mapped to `GL_INVALID_VALUE`/`GL_INVALID_OPERATION` by
/// the entry point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListError {
    /// The list name is 0, or is not a generated name.
    InvalidValue,
    /// The command is illegal in the current state, e.g. `glEndList` with no
    /// list being compiled, or executing a list while compiling one.
    InvalidOperation,
    /// A list calls itself, directly or through another list.
    Recursion,
    /// Lists are nested deeper than [`MAX_NESTING`].
    TooDeep,
}

impl ListError {
    /// The GL error this failure reports.
    pub fn gl_error(self) -> u32 {
        match self {
            ListError::InvalidValue => 0x0501,          // GL_INVALID_VALUE
            ListError::InvalidOperation => 0x0502,      // GL_INVALID_OPERATION
            ListError::Recursion => 0x0502,             // GL_INVALID_OPERATION
            ListError::TooDeep => 0x0502,               // GL_INVALID_OPERATION
        }
    }
}

/// One recorded desktop GL command.
///
/// Arguments are stored exactly as the caller supplied them (not pre-multiplied
/// or normalised), so replay reproduces the original call sequence against
/// whatever state exists when the list is called.
#[derive(Clone, Debug, PartialEq)]
pub enum ListOp {
    MatrixMode(MatrixMode),
    LoadIdentity,
    Load(Matrix),
    Multiply(Matrix),
    Translate([f64; 3]),
    Rotate { degrees: f64, axis: [f64; 3] },
    Scale([f64; 3]),
    Ortho([f64; 6]),
    Frustum([f64; 6]),
    PushMatrix,
    PopMatrix,
    ActiveTexture(u32),
    ClientActiveTexture(u32),
    BindTexture { target: u32, texture: u32 },
    Enable(u32),
    Disable(u32),
    Color([f32; 4]),
    Normal([f32; 3]),
    /// A `glTexCoord*` call. The texture unit is whatever `ClientActiveTexture`
    /// selected at the time the operation is applied, matching desktop GL.
    TexCoord([f64; 4]),
    MultiTexCoord { target: u32, coord: [f64; 4] },
    /// A compiled `glBegin`/`glEnd` block. Storing the tessellated batch rather
    /// than the original vertices means replay does not re-run quad and polygon
    /// splitting, and the vertex data survives the list.
    Draw(Batch),
    /// A nested `glCallList`.
    Call(u32),
}

impl ListOp {
    /// Whether this operation changes the list-compile state itself. Such
    /// operations are never captured: `glNewList`/`glEndList` inside a list are
    /// illegal in desktop GL.
    pub fn is_list_control(&self) -> bool {
        matches!(self, ListOp::Call(_))
    }
}

/// Replay target. The implementor applies one operation to the live pipeline.
pub trait ListExecutor {
    fn apply(&mut self, op: &ListOp) -> Result<(), ListError>;
}

/// Counters for a [`DisplayLists`] instance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListStats {
    /// Compiled (non-reserved) lists currently owned.
    pub lists: usize,
    /// `glCallList`/`glCallLists` executions that replayed at least one list.
    pub calls: u64,
    /// Operations handed to the executor, including nested lists' operations.
    pub ops: u64,
    /// Rejected commands.
    pub errors: u64,
}

#[derive(Clone, Debug)]
enum Slot {
    /// Generated by `glGenLists` but never compiled; calling it does nothing.
    Reserved,
    Compiled(Vec<ListOp>),
}

#[derive(Debug)]
struct Recording {
    name: u32,
    ops: Vec<ListOp>,
}

/// The set of display lists owned by one GL context.
///
/// Like the rest of the compatibility state this is a plain struct: the owner
/// decides its lifetime. It must be one instance per GL context, not per thread.
#[derive(Debug)]
pub struct DisplayLists {
    slots: BTreeMap<u32, Slot>,
    next: u32,
    base: u32,
    recording: Option<Recording>,
    calls: u64,
    ops: u64,
    errors: u64,
}

impl Default for DisplayLists {
    fn default() -> Self {
        Self::new()
    }
}

impl DisplayLists {
    pub fn new() -> Self {
        // Name 0 is reserved by GL as "no list", so allocation starts at 1.
        Self { slots: BTreeMap::new(), next: 1, base: 0, recording: None, calls: 0, ops: 0, errors: 0 }
    }

    /// `glGenLists`: reserve one contiguous block of `count` names.
    ///
    /// Returns the first name, or 0 when `count` is 0 or the name space is
    /// exhausted, which is how desktop GL reports failure.
    pub fn gen_lists(&mut self, count: u32) -> u32 {
        if count == 0 {
            return 0;
        }
        let start = self.next;
        // `start + count` must stay in range and must not wrap to 0.
        let end = match start.checked_add(count) {
            Some(end) if end > start => end,
            _ => {
                self.errors += 1;
                return 0;
            }
        };
        for name in start..end {
            self.slots.insert(name, Slot::Reserved);
        }
        self.next = end;
        start
    }

    /// `glDeleteLists`: drop the block starting at `first`.
    ///
    /// Deleting names that were never generated is ignored, as in desktop GL.
    pub fn delete_lists(&mut self, first: u32, count: u32) -> Result<(), ListError> {
        if let Some(recording) = &self.recording {
            let end = first.saturating_add(count);
            if count > 0 && (first..end).contains(&recording.name) {
                self.errors += 1;
                return Err(ListError::InvalidOperation);
            }
        }
        for name in first..first.saturating_add(count) {
            self.slots.remove(&name);
        }
        Ok(())
    }

    /// `glIsList`: true once a list has been compiled.
    pub fn is_list(&self, name: u32) -> bool {
        matches!(self.slots.get(&name), Some(Slot::Compiled(_)))
    }

    /// Whether `name` was handed out by [`Self::gen_lists`] and not deleted.
    pub fn is_generated(&self, name: u32) -> bool {
        self.slots.contains_key(&name)
    }

    /// `glNewList`.
    pub fn new_list(&mut self, name: u32) -> Result<(), ListError> {
        if self.recording.is_some() {
            self.errors += 1;
            return Err(ListError::InvalidOperation);
        }
        if name == 0 || !self.slots.contains_key(&name) {
            // A non-generated name is reported as invalid rather than being
            // silently created, so a caller that leaks names sees the bug.
            self.errors += 1;
            return Err(ListError::InvalidValue);
        }
        self.recording = Some(Recording { name, ops: Vec::new() });
        Ok(())
    }

    /// `glEndList`: publish the compiled list. An empty compilation is a valid,
    /// existing list.
    pub fn end_list(&mut self) -> Result<u32, ListError> {
        let Some(recording) = self.recording.take() else {
            self.errors += 1;
            return Err(ListError::InvalidOperation);
        };
        self.slots.insert(recording.name, Slot::Compiled(recording.ops));
        Ok(recording.name)
    }

    /// The list currently being compiled, if any.
    pub fn recording_name(&self) -> Option<u32> {
        self.recording.as_ref().map(|r| r.name)
    }

    /// Number of operations captured into the list being compiled.
    pub fn recorded_ops(&self) -> usize {
        self.recording.as_ref().map_or(0, |r| r.ops.len())
    }

    /// Capture `op` if a list is being compiled. Returns whether it was stored,
    /// so a caller can skip the execution it would otherwise do.
    pub fn record(&mut self, op: ListOp) -> bool {
        match &mut self.recording {
            Some(recording) => {
                recording.ops.push(op);
                true
            }
            None => false,
        }
    }

    /// `glCallList`.
    ///
    /// Returns the number of operations applied. Calling name 0, an empty list,
    /// or a reserved (never compiled) name applies nothing and is not an error.
    pub fn call_list(&mut self, name: u32, executor: &mut dyn ListExecutor) -> Result<usize, ListError> {
        if self.recording.is_some() {
            self.errors += 1;
            return Err(ListError::InvalidOperation);
        }
        // Clone the operations out so replay can take `&mut self` for nested
        // calls; list contents are small compared with the draws they contain.
        let ops = match self.slots.get(&name) {
            Some(Slot::Compiled(ops)) => ops.clone(),
            _ => return Ok(0),
        };
        if ops.is_empty() {
            return Ok(0);
        }
        self.calls += 1;
        let mut active = vec![name];
        self.replay(&ops, executor, &mut active)
    }

    /// `glCallLists` after the entry point has decoded the names: each entry
    /// executes `glCallList(base + entry)` in order.
    pub fn call_lists(&mut self, names: &[u32], executor: &mut dyn ListExecutor) -> Result<usize, ListError> {
        let base = self.base;
        let mut applied = 0;
        for name in names {
            // A `glCallLists` element that names no list is a no-op, like
            // `glCallList`, so one bad name cannot abort the batch.
            applied += self.call_list(base.wrapping_add(*name), executor)?;
        }
        Ok(applied)
    }

    /// `glListBase`.
    pub fn list_base(&self) -> u32 {
        self.base
    }

    /// `glListBase`.
    pub fn set_list_base(&mut self, base: u32) {
        self.base = base;
    }

    /// The operations of a compiled list, without replaying them. Used by the
    /// caller for introspection and tests.
    pub fn ops(&self, name: u32) -> Option<&[ListOp]> {
        match self.slots.get(&name) {
            Some(Slot::Compiled(ops)) => Some(ops),
            _ => None,
        }
    }

    /// Number of compiled lists.
    pub fn len(&self) -> usize {
        self.slots.values().filter(|slot| matches!(slot, Slot::Compiled(_))).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn counters(&self) -> ListStats {
        ListStats { lists: self.len(), calls: self.calls, ops: self.ops, errors: self.errors }
    }

    /// Drop every list and reset the counters, as when a context is destroyed.
    pub fn reset(&mut self) {
        let base = self.base;
        *self = Self { base, ..Self::new() };
    }

    fn replay(&mut self, ops: &[ListOp], executor: &mut dyn ListExecutor, active: &mut Vec<u32>) -> Result<usize, ListError> {
        let mut applied = 0;
        for op in ops {
            if let ListOp::Call(name) = op {
                let name = *name;
                if active.contains(&name) {
                    self.errors += 1;
                    return Err(ListError::Recursion);
                }
                if active.len() >= MAX_NESTING {
                    self.errors += 1;
                    return Err(ListError::TooDeep);
                }
                match self.slots.get(&name) {
                    Some(Slot::Compiled(inner)) if !inner.is_empty() => {
                        let inner = inner.clone();
                        active.push(name);
                        applied += self.replay(&inner, executor, active)?;
                        active.pop();
                    }
                    // Calling an empty or unknown name is a no-op.
                    _ => {}
                }
                continue;
            }
            executor.apply(op)?;
            self.ops += 1;
            applied += 1;
        }
        Ok(applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::immediate::{DrawMode, Vertex};

    /// Records the operations it is asked to apply so ordering can be asserted.
    #[derive(Default)]
    struct Collector {
        ops: Vec<ListOp>,
        fail_at: Option<usize>,
    }

    impl ListExecutor for Collector {
        fn apply(&mut self, op: &ListOp) -> Result<(), ListError> {
            if self.fail_at == Some(self.ops.len()) {
                return Err(ListError::InvalidOperation);
            }
            self.ops.push(op.clone());
            Ok(())
        }
    }

    fn translation_op(x: f64) -> ListOp {
        ListOp::Translate([x, 0., 0.])
    }

    fn batch(positions: &[[f32; 4]]) -> Batch {
        Batch {
            mode: DrawMode::Triangles,
            vertices: positions
                .iter()
                .map(|position| Vertex { position: *position, color: [1.; 4], tex_coord: [0.; 4] })
                .collect(),
        }
    }

    fn compile(lists: &mut DisplayLists, name: u32, ops: &[ListOp]) {
        lists.new_list(name).expect("generated name compiles");
        for op in ops {
            assert!(lists.record(op.clone()));
        }
        assert_eq!(lists.end_list(), Ok(name));
    }

    #[test]
    fn generated_names_are_contiguous_and_not_lists_until_compiled() {
        let mut lists = DisplayLists::new();
        let first = lists.gen_lists(3);
        assert_eq!(first, 1, "glGenLists must not hand out name 0");
        assert!(lists.is_generated(first + 1));
        assert!(!lists.is_list(first), "a reserved name is not a list yet");
        assert!(lists.is_empty());

        compile(&mut lists, first, &[ListOp::LoadIdentity]);
        assert!(lists.is_list(first));
        assert_eq!(lists.len(), 1);

        // A second block starts where the first ended.
        assert_eq!(lists.gen_lists(2), first + 3);
        assert_eq!(lists.gen_lists(0), 0, "glGenLists(0) is a failure in GL");
        assert_eq!(lists.counters().errors, 0, "asking for no names is not an error");
    }

    #[test]
    fn ops_are_captured_only_while_compiling_and_end_list_publishes_them() {
        let mut lists = DisplayLists::new();
        let name = lists.gen_lists(1);

        assert!(!lists.record(translation_op(1.)), "nothing is captured outside a list");
        assert_eq!(lists.end_list(), Err(ListError::InvalidOperation));

        lists.new_list(name).expect("name was generated");
        assert_eq!(lists.recording_name(), Some(name));
        assert!(lists.record(translation_op(2.)));
        assert!(lists.record(ListOp::PushMatrix));
        assert_eq!(lists.recorded_ops(), 2);
        assert!(!lists.is_list(name), "a list is not callable before glEndList");
        lists.end_list().expect("compilation was open");

        assert_eq!(lists.recording_name(), None);
        assert_eq!(lists.ops(name), Some(&[translation_op(2.), ListOp::PushMatrix][..]));
    }

    #[test]
    fn compiling_twice_requires_end_list_and_rejects_ungenerated_names() {
        let mut lists = DisplayLists::new();
        let name = lists.gen_lists(1);

        assert_eq!(lists.new_list(0), Err(ListError::InvalidValue), "name 0 is never a list");
        assert_eq!(lists.new_list(9999), Err(ListError::InvalidValue), "ungenerated names are rejected");

        lists.new_list(name).expect("valid name");
        assert_eq!(lists.new_list(name + 1), Err(ListError::InvalidOperation), "lists do not nest");
        lists.end_list().expect("still open");

        // Recompiling an existing name replaces its contents, as glNewList does.
        compile(&mut lists, name, &[ListOp::LoadIdentity]);
        assert_eq!(lists.ops(name), Some(&[ListOp::LoadIdentity][..]));
    }

    #[test]
    fn call_list_replays_operations_in_order() {
        let mut lists = DisplayLists::new();
        let name = lists.gen_lists(1);
        compile(
            &mut lists,
            name,
            &[ListOp::MatrixMode(MatrixMode::ModelView), translation_op(3.), ListOp::PushMatrix, ListOp::Color([1., 0., 0., 1.])],
        );

        let mut collector = Collector::default();
        let applied = lists.call_list(name, &mut collector).expect("compiled list replays");
        assert_eq!(applied, 4);
        assert_eq!(
            collector.ops,
            vec![ListOp::MatrixMode(MatrixMode::ModelView), translation_op(3.), ListOp::PushMatrix, ListOp::Color([1., 0., 0., 1.])]
        );
        let stats = lists.counters();
        assert_eq!((stats.calls, stats.ops), (1, 4));

        // Replaying again re-applies everything: lists are not consumed.
        let mut second = Collector::default();
        assert_eq!(lists.call_list(name, &mut second), Ok(4));
        assert_eq!(second.ops.len(), 4);
    }

    #[test]
    fn name_zero_reserved_and_empty_lists_are_silent_no_ops() {
        let mut lists = DisplayLists::new();
        let reserved = lists.gen_lists(1);
        let empty = lists.gen_lists(1);
        compile(&mut lists, empty, &[]);
        assert!(lists.is_list(empty), "a compiled empty list is still a list");

        let mut collector = Collector::default();
        assert_eq!(lists.call_list(0, &mut collector), Ok(0));
        assert_eq!(lists.call_list(reserved, &mut collector), Ok(0), "never compiled");
        assert_eq!(lists.call_list(empty, &mut collector), Ok(0), "empty");
        assert_eq!(lists.call_list(4242, &mut collector), Ok(0), "unknown name");
        assert!(collector.ops.is_empty());
        assert_eq!(lists.counters().calls, 0, "no-ops are not counted as executions");
        assert_eq!(lists.counters().errors, 0, "no-ops are not errors");
    }

    #[test]
    fn begin_end_blocks_are_stored_as_tessellated_batches() {
        let mut lists = DisplayLists::new();
        let name = lists.gen_lists(1);
        let stored = batch(&[[0., 0., 0., 1.], [1., 0., 0., 1.], [1., 1., 0., 1.]]);
        compile(&mut lists, name, &[ListOp::Draw(stored.clone())]);

        // The batch is recoverable without replay, which is what lets a caller
        // upload it once instead of re-tessellating per call.
        assert_eq!(lists.ops(name), Some(&[ListOp::Draw(stored.clone())][..]));
        let mut collector = Collector::default();
        lists.call_list(name, &mut collector).expect("replays");
        assert_eq!(collector.ops, vec![ListOp::Draw(stored)]);
    }

    #[test]
    fn nested_calls_are_inlined_and_recursion_is_refused() {
        let mut lists = DisplayLists::new();
        let inner = lists.gen_lists(1);
        let outer = lists.gen_lists(1);
        compile(&mut lists, inner, &[translation_op(1.), translation_op(2.)]);
        compile(&mut lists, outer, &[translation_op(0.), ListOp::Call(inner), translation_op(3.)]);

        let mut collector = Collector::default();
        assert_eq!(lists.call_list(outer, &mut collector), Ok(4), "nested ops count once each");
        assert_eq!(
            collector.ops,
            vec![translation_op(0.), translation_op(1.), translation_op(2.), translation_op(3.)],
            "nested list runs at the point it is called"
        );

        // Direct self-reference.
        let selfish = lists.gen_lists(1);
        compile(&mut lists, selfish, &[ListOp::Call(selfish)]);
        let mut collector = Collector::default();
        assert_eq!(lists.call_list(selfish, &mut collector), Err(ListError::Recursion));

        // Mutual reference: inner -> outer -> inner.
        compile(&mut lists, inner, &[ListOp::Call(outer)]);
        let mut collector = Collector::default();
        assert_eq!(lists.call_list(outer, &mut collector), Err(ListError::Recursion));
        assert_eq!(ListError::Recursion.gl_error(), 0x0502);
    }

    #[test]
    fn nesting_deeper_than_the_limit_is_refused() {
        let mut lists = DisplayLists::new();
        let names: Vec<u32> = (0..MAX_NESTING as u32 + 2).map(|_| lists.gen_lists(1)).collect();
        // Each list calls the next, forming a chain longer than MAX_NESTING.
        for (index, name) in names.iter().enumerate() {
            let ops = match names.get(index + 1) {
                Some(next) => vec![ListOp::Call(*next)],
                None => vec![translation_op(1.)],
            };
            compile(&mut lists, *name, &ops);
        }
        // Undo the tail so the chain is acyclic but long.
        compile(&mut lists, *names.last().unwrap(), &[translation_op(1.)]);

        let mut collector = Collector::default();
        assert_eq!(lists.call_list(names[0], &mut collector), Err(ListError::TooDeep));
    }

    #[test]
    fn executing_a_list_while_compiling_is_refused() {
        let mut lists = DisplayLists::new();
        let name = lists.gen_lists(1);
        compile(&mut lists, name, &[translation_op(1.)]);

        let mut collector = Collector::default();
        let second = lists.gen_lists(1);
        lists.new_list(second).expect("second name");
        assert_eq!(lists.call_list(name, &mut collector), Err(ListError::InvalidOperation));
        assert!(collector.ops.is_empty());
        lists.end_list().expect("compilation still open");
    }

    #[test]
    fn call_lists_offsets_every_name_by_the_list_base() {
        let mut lists = DisplayLists::new();
        let first = lists.gen_lists(4);
        compile(&mut lists, first, &[translation_op(10.)]);
        compile(&mut lists, first + 1, &[translation_op(11.)]);
        compile(&mut lists, first + 2, &[translation_op(12.)]);

        // Desktop GL default base is 0, so names are used as-is.
        assert_eq!(lists.list_base(), 0);
        let mut collector = Collector::default();
        assert_eq!(lists.call_lists(&[0, 1, 9], &mut collector), Ok(1), "unknown names are skipped");
        assert_eq!(collector.ops, vec![translation_op(10.), translation_op(11.)]);

        lists.set_list_base(first);
        let mut collector = Collector::default();
        assert_eq!(lists.call_lists(&[0, 1, 2, 7], &mut collector), Ok(3));
        assert_eq!(collector.ops, vec![translation_op(10.), translation_op(11.), translation_op(12.)]);
    }

    #[test]
    fn deleting_lists_removes_them_and_guards_the_open_list() {
        let mut lists = DisplayLists::new();
        let first = lists.gen_lists(3);
        compile(&mut lists, first, &[translation_op(1.)]);
        compile(&mut lists, first + 1, &[translation_op(2.)]);
        assert_eq!(lists.len(), 2);

        lists.delete_lists(first, 2).expect("neither list is being compiled");
        assert!(!lists.is_list(first));
        assert!(!lists.is_list(first + 1));
        assert!(!lists.is_generated(first + 1), "the name is free to be forgotten");
        assert_eq!(lists.len(), 0);

        // Deleting the block being compiled fails and leaves it open.
        let open = lists.gen_lists(1);
        lists.new_list(open).expect("generated");
        assert_eq!(lists.delete_lists(open, 1), Err(ListError::InvalidOperation));
        lists.end_list().expect("still compiling");
        // Deleting names that were never generated is ignored.
        assert_eq!(lists.delete_lists(9999, 4), Ok(()));
    }

    #[test]
    fn executor_failures_abort_replay_and_keep_counters_honest() {
        let mut lists = DisplayLists::new();
        let name = lists.gen_lists(1);
        compile(&mut lists, name, &[translation_op(1.), translation_op(2.), translation_op(3.)]);

        let mut collector = Collector { fail_at: Some(1), ..Collector::default() };
        assert_eq!(lists.call_list(name, &mut collector), Err(ListError::InvalidOperation));
        assert_eq!(collector.ops, vec![translation_op(1.)], "replay stops at the failure");
        assert_eq!(lists.counters().ops, 1, "only applied operations are counted");
    }

    #[test]
    fn reset_clears_lists_but_keeps_the_list_base() {
        let mut lists = DisplayLists::new();
        let name = lists.gen_lists(1);
        compile(&mut lists, name, &[translation_op(1.)]);
        lists.set_list_base(7);
        let mut collector = Collector::default();
        lists.call_list(name, &mut collector).expect("replays");

        lists.reset();
        assert!(lists.is_empty());
        assert_eq!(lists.list_base(), 7);
        assert_eq!(lists.counters(), ListStats::default());
        assert_eq!(lists.gen_lists(1), 1, "names are available again after a reset");
    }
}
