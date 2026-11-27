import Faux.Clock

namespace Faux

inductive State where
  | initial (value : Val)
  | next (before : State) (edit : Edit)

def State.value : State → Val
  | .initial val => val
  | .next before edit => (transition before.value edit).value
def State.book : State → Book
  | .initial _ => []
  | .next before edit => advance before.book (transition before.value edit).zone
def State.tick (state : State) (path : Path) := level state.book path
theorem tick_mono (state : State) (edit : Edit) (path : Path) :
    state.tick path ≤ (state.next edit).tick path := level_mono ..

def present (value : Val) (path : Path) : Bool := (header value path).isSome
def edge (before : State) (edit : Edit) (path : Path) :=
  present before.value path && (transition before.value edit).keeps path &&
    present (before.next edit).value path

theorem tick_birth (nowLive : present (state.next edit).value path) (cut : ¬ edge state edit path) :
    state.tick path < (state.next edit).tick path := by
  cases h : compileEdit edit state.value with
  | none => simp_all [edge, State.value, transition]
  | some patch =>
    by_cases inside : patch.zone <+: path
    · simpa [State.tick, State.book, transition, h, Patch.finish, advance] using
        (level_strict (book := state.book) inside)
    · simp_all [edge, State.value, transition, Patch.finish, present, header_frame inside, strip_none.mpr inside]

def State.birth : State → Path → Option Nat
  | .initial val, path => if present val path then some 0 else none
  | .next before edit, path =>
    if present (before.next edit).value path then
      if edge before edit path then before.birth path else some ((before.next edit).tick path)
    else none

theorem birth_bound {state : State} (born : state.birth path = some stamp) : stamp ≤ state.tick path := by
  induction state with
  | initial val => simp [State.birth] at born; simp [← born.2]
  | next before edit ih =>
    simp only [State.birth] at born
    split at born <;> try contradiction
    split at born
    · exact Nat.le_trans (ih born) (tick_mono ..)
    · simp_all

theorem birth_present (state : State) (path : Path) : (state.birth path).isSome = present state.value path := by
  induction state with
  | initial val => simp [State.birth, State.value]; split <;> simp_all
  | next before edit ih => simp only [State.birth]; split <;> (try split) <;> simp_all [edge]

structure Occ where
  path : Path
  stamp : Nat
  deriving DecidableEq, Repr

def survive (before : State) (edit : Edit) (old : Occ) : Option Occ :=
  if before.birth old.path = some old.stamp ∧ edge before edit old.path then some old else none

theorem survive_injective (left : survive state edit a = some c) (right : survive state edit b = some c) : a = b := by
  unfold survive at *; split at left <;> split at right <;> simp_all

def run (state : State) (edits : List Edit) := edits.foldl State.next state

theorem tick_run (state : State) (edits : List Edit) (path : Path) : state.tick path ≤ (run state edits).tick path := by
  induction edits generalizing state with
  | nil => exact Nat.le_refl _
  | cons edit tail ih => exact Nat.le_trans (tick_mono ..) (ih (state.next edit))

theorem fresh_ne_past (born : past.birth path = some old) (cut : edge (run past mid) edit path = false)
    (newborn : ((run past mid).next edit).birth path = some new) : new ≠ old := by
  simp only [State.birth, cut, Bool.false_eq_true, ↓reduceIte] at newborn
  have := tick_run past mid path
  have := birth_bound born
  split at newborn <;> try contradiction
  rename_i live
  have := tick_birth live (by simp [cut])
  simp_all; omega

def transport (state : State) (edits : List Edit) (old : Occ) : Option Occ := match edits with
  | [] => some old
  | head :: tail => (survive state head old).bind (transport (state.next head) tail)

theorem transport_append (state : State) (first second : List Edit) (old : Occ) :
    transport state (first ++ second) old = (transport state first old).bind (transport (run state first) second) := by
  induction first generalizing state old with
  | nil => rfl
  | cons edit tail ih => cases h : survive state edit old <;> simp [transport, h, ih, run]

structure Loc where
  root : Nat
  steps : List (Step × Nat)
  rootStamp : Nat
  deriving DecidableEq, Repr

def Loc.path (loc : Loc) : Path := loc.steps.map Prod.fst
def stepWitnesses (start : Path) : List (Step × Nat) → List Occ
  | [] => []
  | (step, stamp) :: tail => let path := start ++ [step]; ⟨path, stamp⟩ :: stepWitnesses path tail
def Loc.witnesses (loc : Loc) : List Occ := ⟨[], loc.rootStamp⟩ :: stepWitnesses [] loc.steps

def formSteps (lookup : Path → Option Nat) (start : Path) : Path → Option (List (Step × Nat))
  | [] => some []
  | step :: tail => do
    let path := start ++ [step]
    let stamp ← lookup path
    return (step, stamp) :: (← formSteps lookup path tail)
def capture (lookup : Path → Option Nat) (root : Nat) (path : Path) : Option Loc := do
  let stamp ← lookup []
  return ⟨root, ← formSteps lookup [] path, stamp⟩
def observe (lookup : Path → Option Nat) (value : Val) (root : Nat) (loc : Loc) : Option Val :=
  if loc.root = root ∧ loc.witnesses.all (fun occ => lookup occ.path == some occ.stamp) then
    some (view loc.path value) else none
def resolve (state : State) := observe state.birth state.value

theorem old_at_next (bounded : stamp ≤ state.tick path) :
    (state.next edit).birth path = some stamp ↔ state.birth path = some stamp ∧ edge state edit path := by
  by_cases live : present (state.next edit).value path
  · by_cases kept : edge state edit path
    · simp [State.birth, live, kept]
    · have := tick_birth live kept; simp [State.birth, live, kept]; omega
  · have cut : ¬ edge state edit path := by simp [edge, live]
    simp [State.birth, live, cut]

theorem transport_at (born : state.birth occ.path = some occ.stamp) (edits : List Edit) :
    transport state edits occ = if (run state edits).birth occ.path = some occ.stamp then some occ else none := by
  induction edits generalizing state with
  | nil => simp [transport, run, born]
  | cons edit tail ih =>
    simp only [transport, survive, born, true_and, run, List.foldl_cons]
    split
    · rename_i kept
      exact ih ((old_at_next (birth_bound born)).mpr ⟨born, kept⟩)
    · rename_i lost
      have gone : (state.next edit).birth occ.path ≠ some occ.stamp := fun h => lost ((old_at_next (birth_bound born)).mp h).2
      have bound := birth_bound born
      have aux (s : State) (es : List Edit) (le : occ.stamp ≤ s.tick occ.path) (dead : s.birth occ.path ≠ some occ.stamp) :
          (run s es).birth occ.path ≠ some occ.stamp := by
        induction es generalizing s with
        | nil => exact dead
        | cons e rest ind => exact ind (s.next e) (Nat.le_trans le (tick_mono ..)) (fun h => dead ((old_at_next le).mp h).1)
      have never := aux (state.next edit) tail (Nat.le_trans bound (tick_mono ..)) gone
      change none = if (run (state.next edit) tail).birth occ.path = some occ.stamp then some occ else none
      simp [never]

def ValidAt (lookup : Path → Option Nat) (loc : Loc) :=
  ∀ occ ∈ loc.witnesses, lookup occ.path = some occ.stamp

theorem observe_ok : observe lookup value root loc = some result ↔
    loc.root = root ∧ ValidAt lookup loc ∧ view loc.path value = result := by
  simp [observe, ValidAt, and_assoc]

theorem formSteps_ok (formed : formSteps lookup start path = some steps) :
    steps.map Prod.fst = path ∧ ∀ occ ∈ stepWitnesses start steps, lookup occ.path = some occ.stamp := by
  induction path generalizing start steps with
  | nil => simp [formSteps] at formed; subst steps; simp [stepWitnesses]
  | cons head tail ih =>
    cases live : lookup (start ++ [head]) <;> simp [formSteps, live] at formed
    cases next : formSteps lookup (start ++ [head]) tail <;> simp [next] at formed
    subst steps
    obtain ⟨names, valid⟩ := ih next
    simp_all [stepWitnesses]

theorem capture_ok (formed : capture lookup root path = some loc) :
    loc.root = root ∧ loc.path = path ∧ ValidAt lookup loc := by
  cases live : lookup [] <;> simp [capture, live] at formed
  cases next : formSteps lookup [] path <;> simp [next] at formed
  subst loc
  obtain ⟨names, valid⟩ := formSteps_ok next
  simp_all [Loc.path, ValidAt, Loc.witnesses]

theorem location_safety (formed : capture state.birth root path = some loc) :
    resolve (run state edits) root loc = some value ↔
    (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧
    view path (run state edits).value = value := by
  obtain ⟨name, addr, valid⟩ := capture_ok formed
  rw [resolve, observe_ok]; simp only [name, addr, true_and]
  apply and_congr_left; intro _; constructor <;> intro h occ mem
  · simp [transport_at (valid occ mem), h occ mem]
  · have carried := h occ mem
    simpa [transport_at (valid occ mem)] using carried

theorem no_resurrection (formed : capture state.birth root path = some loc)
    (member : occ ∈ loc.witnesses) (lost : transport state first occ = none) (later : List Edit) :
    resolve (run state (first ++ later)) root loc = none := by
  cases found : resolve (run state (first ++ later)) root loc with
  | none => rfl
  | some val =>
    have still := ((location_safety formed).mp found).1 occ member
    simp [transport_append, lost] at still

def blockSurvive (state : State) (edits : List Edit) (occ : Occ) : Option Occ :=
  if state.birth occ.path = some occ.stamp ∧ (run state edits).birth occ.path = some occ.stamp
  then some occ else none

theorem block_single (state : State) (edit : Edit) (occ : Occ) :
    blockSurvive state [edit] occ = survive state edit occ := by
  by_cases live : state.birth occ.path = some occ.stamp
  · simp [blockSurvive, survive, run, old_at_next (birth_bound live), live]
  · simp [blockSurvive, survive, live]

theorem block_compose (state : State) (first second : List Edit) (occ : Occ) :
    blockSurvive state (first ++ second) occ =
    (blockSurvive state first occ).bind (blockSurvive (run state first) second) := by
  by_cases born : state.birth occ.path = some occ.stamp
  · have agrees {start : State} {old : Occ} (live : start.birth old.path = some old.stamp) (edits : List Edit) :
        blockSurvive start edits old = transport start edits old := by simp [blockSurvive, transport_at live, live]
    rw [agrees born, transport_append, agrees born]
    by_cases still : (run state first).birth occ.path = some occ.stamp <;> simp [transport_at born, still, agrees]
  · simp [blockSurvive, born]

theorem survive_image (hit : survive state edit old = some new) :
    state.birth old.path = some old.stamp ∧ (state.next edit).birth new.path = some new.stamp := by
  unfold survive at hit; split at hit <;> try contradiction
  rename_i yes; cases hit; exact ⟨yes.1, (old_at_next (birth_bound yes.1)).mpr yes⟩

def projectAt (lookup : Path → Option Nat) (value : Val) (root : Nat) (base : Loc) (step : Step) : Option Loc := do
  let _ ← observe lookup value root base
  let stamp ← lookup (base.path ++ [step])
  return { base with steps := base.steps ++ [(step, stamp)] }

def project (state : State) := projectAt state.birth state.value

private theorem recoverSteps (valid : ∀ occ ∈ stepWitnesses start steps, lookup occ.path = some occ.stamp) :
    formSteps lookup start (steps.map Prod.fst) = some steps := by
  induction steps generalizing start with
  | nil => rfl
  | cons head tail ih =>
    obtain ⟨part, stamp⟩ := head
    have first := valid ⟨start ++ [part],stamp⟩ (by simp [stepWitnesses])
    have rest := ih (start := start ++ [part]) (fun occ mem => valid occ (by simp [stepWitnesses, mem]))
    change lookup (start ++ [part]) = some stamp at first
    simp [formSteps, rest, first]

theorem recapture (valid : ValidAt lookup loc) : capture lookup loc.root loc.path = some loc := by
  obtain ⟨root, steps, stamp⟩ := loc
  have top := valid ⟨[],stamp⟩ (by simp [Loc.witnesses])
  have rest := recoverSteps (lookup := lookup) (steps := steps) (start := []) (fun occ mem => valid occ (by simp [Loc.witnesses,mem]))
  change lookup [] = some stamp at top
  simp [capture, Loc.path,rest,top]

private theorem extendSteps (old : formSteps lookup start path = some steps)
    (newSlot : lookup ((start ++ path) ++ [part]) = some stamp) :
    formSteps lookup start (path ++ [part]) = some (steps ++ [(part,stamp)]) := by
  induction path generalizing start steps with
  | nil => simp [formSteps] at old; subst steps; simp at newSlot; simp [formSteps,newSlot]
  | cons head tail ih =>
    cases first : lookup (start ++ [head]) <;> simp [formSteps, first] at old
    cases rest : formSteps lookup (start ++ [head]) tail <;> simp [rest] at old
    subst steps
    simp [formSteps, first, ih rest (by simpa using newSlot)]

theorem project_captured (success : projectAt lookup value root base part = some loc) :
    capture lookup root (base.path ++ [part]) = some loc := by
  cases read : observe lookup value root base <;> simp [projectAt, read] at success
  cases last : lookup (base.path ++ [part]) <;> simp [last] at success
  subst loc
  obtain ⟨rfl,valid,_⟩ := observe_ok.mp read
  have top := valid ⟨[],base.rootStamp⟩ (by simp [Loc.witnesses])
  have old := recoverSteps (lookup := lookup) (start := []) (steps := base.steps)
    (fun occ mem => valid occ (by simp [Loc.witnesses, mem]))
  have ext := extendSteps old (by simpa [Loc.path] using last)
  change lookup [] = some base.rootStamp at top
  simp [capture, Loc.path, ext, top]

end Faux
