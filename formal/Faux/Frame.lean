import Faux.Exec

namespace Faux

def compatible (left right : Loc) : Bool := left.witnesses.all fun first =>
  right.witnesses.all fun second => first.path != second.path || first.stamp == second.stamp
def witnessedPrefix (left right : Loc) : Bool :=
  left.root == right.root && decide (left.path <+: right.path) && compatible left right
def overlap (left right : Loc) : Bool := witnessedPrefix left right || witnessedPrefix right left

theorem overlap_symmetric (left right : Loc) : overlap left right = overlap right left := Bool.or_comm ..
theorem prefix_overlap (pre : witnessedPrefix left right) : overlap left right := by simp [overlap, pre]

private theorem below_start (start : Path) (steps : List (Step × Nat))
    (member : occ ∈ stepWitnesses start steps) : start.length < occ.path.length := by
  induction steps generalizing start with
  | nil => simp [stepWitnesses] at member
  | cons head tail ih =>
    obtain ⟨step, stamp⟩ := head
    rcases List.mem_cons.mp member with rfl | mem
    · simp
    · have := ih _ mem; simp at this; omega

private theorem consistent (start : Path) (steps : List (Step × Nat)) (stamp : Nat)
    (first : a ∈ Occ.mk start stamp :: stepWitnesses start steps)
    (second : b ∈ Occ.mk start stamp :: stepWitnesses start steps) (same : a.path = b.path) : a.stamp = b.stamp := by
  induction steps generalizing start stamp with
  | nil => simp_all [stepWitnesses]
  | cons head tail ih =>
    obtain ⟨step, token⟩ := head
    rcases List.mem_cons.mp first with rfl | mem <;> rcases List.mem_cons.mp second with rfl | next
    · rfl
    · have := below_start _ _ next; simp [← same] at this
    · have := below_start _ _ mem; simp [same] at this
    · exact ih _ token mem next

private theorem step_append (start : Path) (before after_ : List (Step × Nat)) :
    stepWitnesses start (before ++ after_) = stepWitnesses start before ++
    stepWitnesses (start ++ before.map Prod.fst) after_ := by
  induction before generalizing start with
  | nil => simp [stepWitnesses]
  | cons head tail ih => obtain ⟨step, token⟩ := head; simp [stepWitnesses, ih]

theorem structural_prefix_overlap (root : left.root = right.root) (token : left.rootStamp = right.rootStamp)
    (pre : left.steps <+: right.steps) : overlap left right := by
  obtain ⟨suffix, eq⟩ := pre
  have addr : left.path <+: right.path := ⟨suffix.map Prod.fst, by simp [Loc.path, ← eq]⟩
  apply prefix_overlap
  simp only [witnessedPrefix, root, beq_self_eq_true, addr, decide_true, Bool.true_and]
  simp only [compatible, List.all_eq_true]; intro a first b second
  by_cases same : a.path = b.path
  · have lifted : a ∈ right.witnesses := by
      simp only [Loc.witnesses, ← eq, step_append, ← token, List.mem_cons, List.mem_append] at *
      grind
    have stamps := consistent [] right.steps right.rootStamp lifted second same
    simp [stamps]
  · simp [same]

theorem valid_compatible (leftOk : ValidAt lookup left) (rightOk : ValidAt lookup right) : compatible left right := by
  simp only [compatible, List.all_eq_true]; intro first mem second other
  by_cases same : first.path = second.path
  · have firstLive := leftOk first mem; have secondLive := rightOk second other
    simp_all
  · simp [same]

theorem witness_prefix {occ : Occ} {loc : Loc} (mem : occ ∈ loc.witnesses) : occ.path <+: loc.path := by
  have aux (start : Path) (steps : List (Step × Nat)) (member : occ ∈ stepWitnesses start steps) :
      occ.path <+: start ++ steps.map Prod.fst := by
    induction steps generalizing start with
    | nil => simp [stepWitnesses] at member
    | cons head tail ih =>
      obtain ⟨step, stamp⟩ := head
      simp only [stepWitnesses, List.mem_cons] at member
      rcases member with rfl | rest
      · exact ⟨tail.map Prod.fst, by simp⟩
      · simpa using ih _ rest
  rcases List.mem_cons.mp mem with rfl | rest
  · exact List.nil_prefix
  · simpa [Loc.path] using aux [] loc.steps rest


theorem view_frame {write read : Path} (apart : ¬ write <+: read) (other : ¬ read <+: write) :
    view read (graft write old new) = view read old := by
  have sep {path : Path} (inside : write <+: path) : strip read path = none :=
    strip_none.mpr fun pre => (List.prefix_or_prefix_of_prefix inside pre).elim apart other
  have base : view read (under write new) = [] := by
    induction new with
    | nil => rfl
    | cons entry tail ih => simpa [view, under, sep (List.prefix_append write entry.1)] using ih
  induction old with
  | nil => simpa [graft, view] using base
  | cons entry tail ih =>
    obtain ⟨path, cell⟩ := entry
    cases h : strip write path with
    | none => cases h' : strip read path <;> simp_all [view, graft]
    | some rest =>
      have no := sep (List.prefix_iff_exists_eq_append.mpr ⟨rest, strip_some.mp h⟩)
      simpa [view, graft, h, no] using ih

def writeAt (state : State) (root : Nat) (loc : Loc) (replacement : Val) : Option State := do
  let _ ← resolve state root loc
  return state.next ⟨loc.path, .assign replacement⟩

theorem write_frame (apart : overlap writer reader = false)
    (writes : writeAt state root writer replacement = some afterState)
    (reads : resolve state root reader = some val) : resolve afterState root reader = some val := by
  cases w : resolve state root writer <;> simp [writeAt, w] at writes
  subst afterState
  obtain ⟨same, good, _⟩ := observe_ok.mp w
  obtain ⟨name, valid, readVal⟩ := observe_ok.mp reads
  have both := valid_compatible good valid; have reverse := valid_compatible valid good
  have diff : ¬ writer.path <+: reader.path ∧ ¬ reader.path <+: writer.path := by
    simpa [overlap, witnessedPrefix, same, name, both, reverse] using apart
  apply observe_ok.mpr; refine ⟨name, ?_, ?_⟩
  · intro occ member
    have outside : ¬ writer.path <+: occ.path := fun pre => diff.1 (pre.trans (witness_prefix member))
    have old := valid occ member
    have live := birth_present state occ.path; rw [old] at live
    cases h : header state.value writer.path <;>
      simp [State.birth, edge, State.value, transition, compileEdit, h, replace, Patch.finish,
        strip_none.mpr outside, present, header_frame outside, ← show present state.value occ.path = true from live.symm, old] at *
  · cases h : header state.value writer.path <;>
      simpa [State.value, transition, compileEdit, h, replace, Patch.finish, view_frame diff.1 diff.2] using readVal

end Faux
