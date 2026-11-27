import Faux.World

namespace Faux

private theorem guarded {test : Prop} [Decidable test] (result : α) :
    (guard test : Option Unit).bind (fun _ => some result) = some out ↔ test ∧ result = out := by
  by_cases h : test <;> simp [guard, h, failure]

theorem compile_zone (ok : compileEdit edit old = some patch) : edit.target <+: patch.zone := by
  obtain ⟨target, action⟩ := edit
  cases cell : header old target <;> simp [compileEdit, cell] at ok
  rename_i head
  cases action <;> cases head <;> simp [guarded] at ok <;>
    (first | subst patch | obtain ⟨_, rfl⟩ := ok) <;> simp [replace, resize]

def editAt (state : State) (root : Nat) (writer : Loc) (action : Action) : Option State := do
  let _ ← resolve state root writer
  let edit := Edit.mk writer.path action
  let _ ← compileEdit edit state.value
  return state.next edit

theorem edit_survival {state : State} {edit : Edit} (valid : ValidAt state.birth reader) :
    ValidAt (state.next edit).birth reader ↔ ∀ occ ∈ reader.witnesses,
      (transition state.value edit).keeps occ.path ∧ present (state.next edit).value occ.path := by
  have one {occ : Occ} (mem : occ ∈ reader.witnesses) := valid occ mem
  constructor <;> intro hyp occ mem
  · have pre := one mem
    have alive := ((old_at_next (birth_bound pre)).mp (hyp occ mem)).2
    simpa [edge, ← birth_present, pre] using alive
  · have pre := one mem
    apply (old_at_next (birth_bound pre)).mpr
    exact ⟨pre, by simpa [edge, ← birth_present state, pre] using hyp occ mem⟩

theorem edit_frame (apart : overlap writer reader = false)
    (writes : editAt state root writer action = some updated)
    (reads : resolve state root reader = some val) : resolve updated root reader = some val := by
  cases checked : resolve state root writer <;> simp [editAt, checked] at writes
  cases compiled : compileEdit ⟨writer.path, action⟩ state.value <;> simp [compiled] at writes
  rename_i patch
  subst updated
  obtain ⟨name, valid, readVal⟩ := observe_ok.mp reads
  obtain ⟨same, good, _⟩ := observe_ok.mp checked
  have diff : ¬ writer.path <+: reader.path ∧ ¬ reader.path <+: writer.path := by
    simpa [overlap, witnessedPrefix, same, name, valid_compatible good valid, valid_compatible valid good] using apart
  have zone : writer.path <+: patch.zone := compile_zone compiled
  have left : ¬ patch.zone <+: reader.path := fun pre => diff.1 (zone.trans pre)
  have right : ¬ reader.path <+: patch.zone := fun pre =>
    (List.prefix_or_prefix_of_prefix pre zone).elim diff.2 diff.1
  apply observe_ok.mpr; refine ⟨name, (edit_survival valid).mpr ?_, ?_⟩
  · intro occ mem
    have outside : ¬ patch.zone <+: occ.path := fun pre => left (pre.trans (witness_prefix mem))
    have live := birth_present state occ.path
    rw [valid occ mem] at live
    simpa [State.value, transition, compiled, Patch.finish, strip_none.mpr outside, present,
      header_frame outside] using live.symm
  · simpa [State.value, transition, compiled, Patch.finish, view_frame left right] using readVal

def World.edit (world : World) (writer : Loc) (action : Action) : Option World := do
  let state ← world writer.root
  let updated ← editAt state writer.root writer action
  return fun root => if root = writer.root then some updated else world root

theorem world_edit_frame (apart : overlap writer reader = false)
    (writes : World.edit world writer action = some updated)
    (reads : World.read world reader = some val) : World.read updated reader = some val := by
  cases found : world writer.root <;> simp [World.edit, found] at writes
  rename_i original
  cases changed : editAt original writer.root writer action <;> simp [changed] at writes
  subst updated
  by_cases same : reader.root = writer.root
  · simp [World.read, same, found] at reads ⊢
    exact edit_frame apart changed reads
  · simpa [World.read, same] using reads

theorem exec_read_safety {state : State} (formed : capture state.birth root path = some loc)
    (model : Models heap (run state edits)) : heap.resolve root loc = some value ↔
    (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧ view path (run state edits).value = value := by
  rw [← location_safety formed]; exact iff_of_eq (congrArg (· = some value) (resolve_refines model [] root loc))

theorem exec_edit_safety {state : State} (formed : capture state.birth root path = some loc)
    (model : Models heap (run state edits)) (success : heap.checkedApply root loc action = some updated) :
    (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧
    Models updated ((run state edits).next ⟨path, action⟩) := by
  cases resolved : heap.resolve root loc <;> simp [Exec.checkedApply, resolved] at success
  cases compiled : compileEdit ⟨loc.path, action⟩ heap.value <;> simp [compiled] at success
  subst updated
  exact ⟨((exec_read_safety formed model).mp resolved).1, (capture_ok formed).2.1 ▸ apply_models model _⟩

end Faux
