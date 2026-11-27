import Faux.Frame

namespace Faux

abbrev World := Nat → Option State
def World.read (world : World) (loc : Loc) : Option Val := do
  let state ← world loc.root
  resolve state loc.root loc
def World.write (world : World) (loc : Loc) (value : Val) : Option World := do
  let state ← world loc.root
  let next ← writeAt state loc.root loc value
  return fun root => if root = loc.root then some next else world root

theorem world_frame (apart : overlap writer reader = false)
    (writes : World.write world writer replacement = some updated)
    (reads : World.read world reader = some val) : World.read updated reader = some val := by
  cases found : world writer.root <;> simp [World.write, found] at writes
  rename_i original
  cases changed : writeAt original writer.root writer replacement <;> simp [changed] at writes
  subst updated
  by_cases root : reader.root = writer.root
  · simp [World.read, root, found] at reads ⊢
    exact write_frame apart changed reads
  · simpa [World.read, root] using reads

theorem write_safety (formed : capture state.birth root path = some loc) :
    writeAt (run state edits) root loc replacement = some next ↔
    (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧
    next = (run state edits).next ⟨path, .assign replacement⟩ := by
  have addr := (capture_ok formed).2.1
  cases found : resolve (run state edits) root loc with
  | some val =>
    simp [writeAt, found, addr, eq_comm]
    exact fun _ => ((location_safety formed).mp found).1
  | none =>
    have lost : ¬ ∀ occ ∈ loc.witnesses, transport state edits occ = some occ := by
      intro valid
      have access := (location_safety formed).mpr ⟨valid, rfl⟩
      simp [found] at access
    simp [writeAt, found, lost]

end Faux
