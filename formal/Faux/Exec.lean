import Faux.History

namespace Faux

def materialize (value : Val) (label : Path → Nat) : List (Path × Nat) :=
  value.map fun entry => (entry.1, label entry.1)

theorem lookup_materialize (value : Val) (label : Path → Nat) (path : Path) :
    getSlot path (materialize value label) = if present value path then some (label path) else none := by
  induction value with
  | nil => rfl
  | cons entry tail ih =>
    rcases entry with ⟨addr, cell⟩
    by_cases eq : path = addr <;> simp_all [materialize, present, header, getSlot]
    by_cases live : (getSlot path tail).isSome = true <;> simp [live]

structure Exec where
  value : Val
  clock : Book
  slots : List (Path × Nat)

def Exec.init (value : Val) : Exec := ⟨value, [], materialize value fun _ => 0⟩
def Exec.apply (state : Exec) (edit : Edit) : Exec :=
  let change := transition state.value edit
  let clocks := advance state.clock change.zone
  ⟨change.value, clocks, materialize change.value fun path =>
    let fresh := level clocks path
    if change.keeps path then (getSlot path state.slots).getD fresh else fresh⟩
def Exec.resolve (state : Exec) := observe (fun path => getSlot path state.slots) state.value

def Exec.checkedApply (machine : Exec) (root : Nat) (loc : Loc) (action : Action) : Option Exec := do
  let _ ← machine.resolve root loc
  let edit := Edit.mk loc.path action
  let _ ← compileEdit edit machine.value
  return machine.apply edit

structure Models (machine : Exec) (spec : State) : Prop where
  value : machine.value = spec.value
  clock : machine.clock = spec.book
  slots : ∀ path, getSlot path machine.slots = spec.birth path

theorem init_models (value : Val) : Models (.init value) (.initial value) :=
  ⟨rfl, rfl, fun path => lookup_materialize value (fun _ => 0) path⟩

theorem apply_models (before : Models machine spec) (edit : Edit) : Models (machine.apply edit) (spec.next edit) := by
  constructor
  · simp [Exec.apply, before.value, State.value]
  · simp [Exec.apply, before.clock, State.book, before.value]
  · intro path
    simp only [Exec.apply, lookup_materialize, before.value, before.slots, before.clock, State.birth, edge, State.value, State.tick, State.book]
    have live := birth_present spec path
    cases old : spec.birth path <;> rw [old] at live <;>
      by_cases kept : (transition spec.value edit).keeps path = true <;> by_cases existsNow : present (transition spec.value edit).value path = true <;> simp_all

theorem resolve_refines (before : Models machine spec) (edits : List Edit) (root : Nat) (loc : Loc) :
    (edits.foldl Exec.apply machine).resolve root loc = resolve (run spec edits) root loc := by
  induction edits generalizing machine spec with
  | nil => simp [Exec.resolve, resolve, run, funext before.slots, before.value]
  | cons edit tail ih => exact ih (apply_models before edit)

end Faux
