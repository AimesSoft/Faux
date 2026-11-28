import Faux.Core.PositionTrace

namespace Faux.Core

abbrev RootTable := Std.TreeMap Nat Exec

def RootTable.lookup (roots : RootTable) : Machines := fun root => roots[root]?

private theorem lookup_insert (roots : RootTable) (root : Nat) (machine : Exec) :
    RootTable.lookup (roots.insert root machine) = roots.lookup.set root (some machine) := by
  funext index; simp only [RootTable.lookup, Machines.set, Std.TreeMap.getElem?_insert, Std.compare_eq_iff_eq]; by_cases h : root = index <;> simp [h, Ne.symm]

private theorem lookup_erase (roots : RootTable) (root : Nat) :
    RootTable.lookup (roots.erase root) = roots.lookup.set root none := by
  funext index; simp only [RootTable.lookup, Machines.set, Std.TreeMap.getElem?_erase, Std.compare_eq_iff_eq]; by_cases h : root = index <;> simp [h, Ne.symm]

structure Heap where
  roots : RootTable := ∅
  serial : Nat := 1
  reachable : ∃ world, PositionTrace serial roots.lookup world := by exact ⟨_,.empty⟩
  resources : Table Id Nat := []
  cells : List Nat := []
  entities : List Nat := []
  components : Table (Nat × Id) Nat := []
  nextEntity : Nat := 1
  deriving Inhabited

def Heap.machines (heap : Heap) := heap.roots.lookup

def Heap.alloc (heap : Heap) (value : Val) : Heap :=
  {heap with
   roots := heap.roots.insert heap.serial (.init value)
   serial := heap.serial+1
   reachable := by
    obtain ⟨_,trace⟩ := heap.reachable; rw [lookup_insert]; exact ⟨_,trace.alloc value⟩}

def Heap.reserve (heap : Heap) : Heap :=
  {heap with serial := heap.serial+1, reachable := by obtain ⟨_,trace⟩ := heap.reachable; exact ⟨_,trace.reserve⟩}

def Heap.retire (heap : Heap) (root : Nat) : Heap :=
  {heap with
   roots := heap.roots.erase root
   reachable := by
    obtain ⟨_,trace⟩ := heap.reachable; rw [lookup_erase]; exact ⟨_,trace.retire root⟩}

def Heap.localCell (heap : Heap) (value : Val) : Heap :=
  {heap.alloc value with cells := heap.serial :: heap.cells}

def Heap.removeComponent (heap : Heap) (entity : Nat) (id : Id) : Heap :=
  match heap.components.lookup (entity,id) with
  | none => heap
  | some root => {heap.retire root with components := heap.components.filter (·.1 != (entity,id))}

def Heap.install (heap : Heap) (entity : Nat) (id : Id) (value : Val) : Heap :=
  {(heap.removeComponent entity id).alloc value with components := put heap.components (entity,id) heap.serial}

def Heap.edit (heap : Heap) (loc : Loc) (action : Action) : Option Heap :=
  match found : heap.machines loc.root with
  | none => none
  | some machine => match changed : machine.checkedApply loc.root loc action with
    | none => none
    | some next => some {heap with
                         roots := heap.roots.insert loc.root next
                         reachable := by
                           obtain ⟨world,trace⟩ := heap.reachable
                           rw [lookup_insert]
                           have success : PositionOp.exec heap.machines (.edit loc action) = some ((),heap.machines.set loc.root (some next)) := by
                             simp [PositionOp.exec, Machines.edit, found, changed]
                           obtain ⟨spec,_,after⟩ := trace_step trace _ success
                           exact ⟨spec,after⟩}

theorem heap_edit_eq (heap : Heap) (loc : Loc) (action : Action) :
    (heap.edit loc action).map Heap.machines = heap.machines.edit loc action := by
  unfold Heap.edit Machines.edit
  split <;> rename_i h <;> simp [h]
  split <;> rename_i h <;> simp [h, Heap.machines, lookup_insert]

def Heap.putKey (heap : Heap) (loc : Loc) (key : Nat) (value : Val) : Option Heap := do
  let old ← heap.machines.read loc
  heap.edit loc (upsertAction old key value)

@[inline] def Heap.perform (heap : Heap) : PositionOp α → Option (α × Heap)
  | .form root path => (heap.machines.form root path).map (·,heap)
  | .project loc step => (heap.machines.extend loc step).map (·,heap)
  | .read loc => (heap.machines.read loc).map (·,heap)
  | .probe loc => some (heap.machines.read loc,heap)
  | .overlap left right => some (overlap left right,heap)
  | .edit loc action => (heap.edit loc action).map ((),·)
  | .putKey loc key value => (heap.putKey loc key value).map ((),·)

theorem heap_perform_eq (heap : Heap) (op : PositionOp α) :
    (heap.perform op).map (fun (result,next) => (result,next.machines)) = op.exec heap.machines := by
  cases op <;> simp [Heap.perform, PositionOp.exec, Option.map_map, Function.comp_def]
  · rw [← heap_edit_eq]; simp [Function.comp_def]
  · rename_i loc key value
    cases found : heap.machines.read loc <;> simp [Heap.putKey, Machines.putKey, found, ← heap_edit_eq, Function.comp_def]

theorem heap_correspondence (heap : Heap) : ∃ world, PositionTrace heap.serial heap.machines world ∧ ∀ {α} (op : PositionOp α),
    (heap.perform op).map (fun (result,next) => (result,next.machines)) =
    (op.spec world).map (fun (result,next) => (result,implement next)) := by
  obtain ⟨world,trace⟩ := heap.reachable
  refine ⟨world,trace,fun op => ?_⟩
  rw [heap_perform_eq, show heap.machines = implement world from trace_refines trace, position_correspondence]

theorem heap_edit_frame {heap updated : Heap} (apart : overlap writer reader = false) (writes : heap.edit writer action = some updated)
    (reads : heap.machines.read reader = some value) : updated.machines.read reader = some value := by
  obtain ⟨_,trace⟩ := heap.reachable
  have changed := congrArg (Option.map Heap.machines) writes
  rw [heap_edit_eq] at changed
  exact trace_edit_frame trace apart changed reads

end Faux.Core
