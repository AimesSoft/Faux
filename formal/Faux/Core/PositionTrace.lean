import Faux.Core.Machines

namespace Faux.Core

-- 只在规格中重放历史；运行器每个根只存 Exec。
def replay : State → Exec
  | .initial value => .init value
  | .next state edit => (replay state).apply edit

theorem replay_models (state : State) : Models (replay state) state := by
  induction state with
  | initial => exact init_models _
  | next _ _ ih => exact apply_models ih _

def implement (world : World) : Machines := fun root => (world root).map replay

def setRoot (world : World) (root : Nat) (state : Option State) : World :=
  fun index => if index = root then state else world index

theorem implement_set : implement (setRoot world root state) =
    (implement world).set root (state.map replay) := by
  funext index; by_cases h : index = root <;> simp [implement, setRoot, Machines.set, h]

theorem form_eq (world : World) (root : Nat) (path : Path) :
    (implement world).form root path = (world root).bind (fun s => capture s.birth root path) := by
  cases h : world root with
  | none => simp [Machines.form, implement, h]
  | some s => simp [Machines.form, implement, h, funext (replay_models s).slots]

theorem extend_eq (world : World) (loc : Loc) (step : Step) : (implement world).extend loc step =
    (world loc.root).bind (fun s => Faux.project s loc.root loc step) := by
  cases h : world loc.root with
  | none => simp [Machines.extend, implement, h]
  | some s => simp [Machines.extend, implement, h, funext (replay_models s).slots, (replay_models s).value, project]

theorem read_eq (world : World) (loc : Loc) : (implement world).read loc = world.read loc := by
  cases h : world loc.root with
  | none => simp [Machines.read, World.read, implement, h]
  | some s => simpa [Machines.read, World.read, implement, h, run] using resolve_refines (replay_models s) [] loc.root loc

theorem edit_eq (world : World) (loc : Loc) (action : Action) :
    (implement world).edit loc action = (world.edit loc action).map implement := by
  cases h : world loc.root with
  | none => simp [Machines.edit, World.edit, implement, h]
  | some s =>
    have eq := resolve_refines (replay_models s) [] loc.root loc
    change (replay s).resolve loc.root loc = resolve s loc.root loc at eq
    cases read : resolve s loc.root loc <;> simp [Machines.edit, World.edit, implement, h, Exec.checkedApply, editAt, eq, read]
    cases compiled : compileEdit ⟨loc.path, action⟩ s.value <;> simp [(replay_models s).value, compiled]
    exact (implement_set (world := world) (root := loc.root) (state := some (s.next ⟨loc.path, action⟩))).symm

inductive PositionOp : Type → Type where
  | form (root : Nat) (path : Path) : PositionOp Loc
  | project (loc : Loc) (step : Step) : PositionOp Loc
  | read (loc : Loc) : PositionOp Val
  | probe (loc : Loc) : PositionOp (Option Val)
  | overlap (left right : Loc) : PositionOp Bool
  | edit (loc : Loc) (action : Action) : PositionOp Unit
  | putKey (loc : Loc) (key : Nat) (value : Val) : PositionOp Unit

def PositionOp.exec (machines : Machines) : PositionOp α → Option (α × Machines)
  | .form root path => (machines.form root path).map (·,machines)
  | .project loc step => (machines.extend loc step).map (·,machines)
  | .read loc => (machines.read loc).map (·,machines)
  | .probe loc => some (machines.read loc,machines)
  | .overlap left right => some (Faux.overlap left right,machines)
  | .edit loc action => (machines.edit loc action).map ((),·)
  | .putKey loc key value => (machines.putKey loc key value).map ((),·)

def PositionOp.spec (world : World) : PositionOp α → Option (α × World)
  | .form root path => ((world root).bind (fun s => capture s.birth root path)).map (·,world)
  | .project loc step => ((world loc.root).bind (fun s => Faux.project s loc.root loc step)).map (·,world)
  | .read loc => (world.read loc).map (·,world)
  | .probe loc => some (world.read loc,world)
  | .overlap left right => some (Faux.overlap left right,world)
  | .edit loc action => (world.edit loc action).map ((),·)
  | .putKey loc key value => do
    let old ← world.read loc
    let world ← world.edit loc (if (header old [.key key]).isSome then .overwriteKey key value else .insertKey key value)
    return ((),world)

theorem position_correspondence (op : PositionOp α) (world : World) :
    op.exec (implement world) = (op.spec world).map (fun (result,next) => (result,implement next)) := by
  cases op <;> simp [PositionOp.exec, PositionOp.spec, form_eq, extend_eq, read_eq, edit_eq, Machines.putKey, upsertAction,
    Option.map_bind, Option.map_map, Function.comp_def]
  congr 1; funext old; cases world.edit _ _ <;> rfl

-- 每次推进就是求值器的一次位置操作、分配、退役，或分配查询游标。
inductive PositionTrace : Nat → Machines → World → Prop where
  | empty : PositionTrace 1 (fun _ => none) (fun _ => none)
  | op (before : PositionTrace serial machines world) (op : PositionOp α)
      (success : op.exec machines = some (result,next)) (model : op.spec world = some (result,spec)) :
      PositionTrace serial next spec
  | alloc (before : PositionTrace serial machines world) (value : Val) :
      PositionTrace (serial+1) (machines.set serial (some (.init value))) (setRoot world serial (some (.initial value)))
  | retire (before : PositionTrace serial machines world) (root : Nat) :
      PositionTrace serial (machines.set root none) (setRoot world root none)
  | reserve (before : PositionTrace serial machines world) : PositionTrace (serial+1) machines world

theorem trace_refines (trace : PositionTrace serial machines world) : machines = implement world := by
  induction trace with
  | empty => rfl
  | op before op success model ih =>
    rw [ih, position_correspondence, model] at success; exact congrArg Prod.snd (Option.some.inj success).symm
  | alloc before value ih => rw [ih, implement_set]; rfl
  | retire before root ih => rw [ih, implement_set]; rfl
  | reserve _ ih => exact ih

theorem trace_step (before : PositionTrace serial machines world) (op : PositionOp α)
    (success : op.exec machines = some (result,next)) :
    ∃ spec, op.spec world = some (result,spec) ∧ PositionTrace serial next spec := by
  have eq := success
  rw [trace_refines before, position_correspondence] at eq
  cases h : op.spec world with
  | none => simp [h] at eq
  | some answer =>
    rcases answer with ⟨res,spec⟩; simp [h] at eq
    obtain ⟨rfl,_⟩ := eq; exact ⟨spec,rfl,.op before op success h⟩

theorem trace_read (trace : PositionTrace serial machines world) (loc : Loc) : machines.read loc = world.read loc := by
  rw [trace_refines trace, read_eq]

theorem trace_no_resurrection (trace : PositionTrace serial machines world)
    (atRoot : world root = some (run state (first ++ later))) (formed : capture state.birth root path = some loc)
    (member : occ ∈ loc.witnesses) (lost : transport state first occ = none) : machines.read loc = none := by
  simpa [trace_read trace, World.read, (capture_ok formed).1, atRoot] using no_resurrection formed member lost later

theorem trace_location_safety (trace : PositionTrace serial machines world)
    (atRoot : world root = some (run state edits)) (formed : capture state.birth root path = some loc) :
    machines.read loc = some value ↔ (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧
    view path (run state edits).value = value := by
  simpa [trace_read trace, World.read, (capture_ok formed).1, atRoot] using location_safety (edits := edits) (value := value) formed

theorem trace_edit_frame (trace : PositionTrace serial machines world) (apart : overlap writer reader = false)
    (writes : machines.edit writer action = some updated) (reads : machines.read reader = some value) :
    updated.read reader = some value := by
  rw [trace_refines trace, edit_eq] at writes
  cases h : world.edit writer action with
  | none => simp [h] at writes
  | some next =>
    simp [h] at writes; subst updated; rw [read_eq]
    exact world_edit_frame apart h ((trace_read trace reader) ▸ reads)

-- 不让任何一个位置操作凭空建立根；建根只有 alloc 一条路径。
private theorem edit_absent (absent : world root = none) (hit : World.edit world loc action = some next) : next root = none := by
  cases found : world loc.root <;> simp [World.edit, found] at hit
  rename_i state
  cases changed : editAt state loc.root loc action <;> simp [changed] at hit
  subst next; by_cases same : root = loc.root <;> simp_all

private theorem op_absent (op : PositionOp α) (absent : world root = none) (hit : op.spec world = some (res,next)) : next root = none := by
  cases op <;> simp [PositionOp.spec, Option.bind_eq_some_iff, Option.map_eq_some_iff] at hit <;> first | grind | exact edit_absent absent hit | obtain ⟨_,_,changed⟩ := hit; exact edit_absent absent changed

theorem trace_fresh (trace : PositionTrace serial machines world) (future : serial ≤ root) : world root = none := by
  induction trace with
  | empty => rfl
  | op before op _ model ih => exact op_absent op (ih future) model
  | @alloc stamp _ _ before value ih => simp [setRoot, show root ≠ stamp by omega, ih (by omega)]
  | retire before dead ih => simp [setRoot, ih future]
  | reserve before ih => exact ih (by omega)

-- 从一个已有堆向前的实际位置操作；只记录成功的状态改变，读和失败不改变堆。
inductive Suffix : Nat → Machines → Nat → Machines → Prop where
  | refl : Suffix serial machines serial machines
  | op (before : Suffix start initial serial machines) (op : PositionOp α)
      (hit : op.exec machines = some (res,next)) : Suffix start initial serial next
  | alloc (before : Suffix start initial serial machines) (value : Val) :
      Suffix start initial (serial+1) (machines.set serial (some (.init value)))
  | retire (before : Suffix start initial serial machines) (root : Nat) : Suffix start initial serial (machines.set root none)
  | reserve (before : Suffix start initial serial machines) : Suffix start initial (serial+1) machines

theorem suffix_model (trace : PositionTrace start initial world) (path : Suffix start initial serial machines) :
    ∃ spec, PositionTrace serial machines spec := by
  induction path with
  | refl => exact ⟨_,trace⟩
  | op _ op hit ih => obtain ⟨_,past⟩ := ih; obtain ⟨_,_,later⟩ := trace_step past op hit; exact ⟨_,later⟩
  | alloc _ value ih => obtain ⟨_,past⟩ := ih; exact ⟨_,past.alloc value⟩
  | retire _ root ih => obtain ⟨_,past⟩ := ih; exact ⟨_,past.retire root⟩
  | reserve _ ih => obtain ⟨_,past⟩ := ih; exact ⟨_,past.reserve⟩

theorem retired_forever (trace : PositionTrace start initial world) (old : root < start) (gone : initial root = none)
    (path : Suffix start initial serial machines) : machines root = none := by
  suffices start ≤ serial ∧ machines root = none from this.2
  induction path with
  | refl => exact ⟨Nat.le_refl _,gone⟩
  | op before op hit ih =>
    obtain ⟨spec,past⟩ := suffix_model trace before
    obtain ⟨_,model,after⟩ := trace_step past op hit
    have absent := ih.2
    rw [trace_refines past] at absent
    rw [trace_refines after]
    exact ⟨ih.1,by simp [implement, op_absent op (by simpa [implement] using absent) model]⟩
  | @alloc stamp _ before value ih => exact ⟨by omega,by simp [Machines.set, show root ≠ stamp by omega, ih.2]⟩
  | retire before dead ih => exact ⟨ih.1,by simp [Machines.set,ih.2]⟩
  | reserve before ih => exact ⟨by omega,ih.2⟩

private theorem end_stamp (lookup : Path → Option Nat) (start : Path) (steps : List (Step × Nat)) (stamp : Nat)
    (top : lookup start = some stamp) (valid : ∀ occ ∈ stepWitnesses start steps, lookup occ.path = some occ.stamp) :
    (lookup (start ++ steps.map Prod.fst)).isSome := by
  induction steps generalizing start stamp with
  | nil => simp [top]
  | cons pair rest ih =>
    rcases pair with ⟨step,birth⟩
    have live := valid ⟨start ++ [step],birth⟩ (by simp [stepWitnesses])
    simpa using ih (start ++ [step]) birth live (fun occ member => valid occ (by simp [stepWitnesses,member]))

private theorem assign_eq_write (state : State) (loc : Loc) (replacement : Val) :
    editAt state loc.root loc (.assign replacement) = writeAt state loc.root loc replacement := by
  cases h : resolve state loc.root loc with
  | none => simp [editAt,writeAt,h]
  | some value =>
    have valid := (observe_ok.mp h).2.1
    have tip := end_stamp state.birth [] loc.steps loc.rootStamp (valid ⟨[],loc.rootStamp⟩ (by simp [Loc.witnesses]))
      (fun occ member => valid occ (by simp [Loc.witnesses,member]))
    have live : (header state.value loc.path).isSome := by simpa [Loc.path, birth_present, present] using tip
    cases cell : header state.value loc.path <;> simp_all [editAt,writeAt,compileEdit]

theorem trace_write_safety (trace : PositionTrace serial machines world)
    (atRoot : world root = some (run state edits)) (formed : capture state.birth root path = some loc) :
    machines.edit loc (.assign value) = some updated ↔
    (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧
    updated = machines.set root (some (replay ((run state edits).next ⟨path,.assign value⟩))) := by
  rw [trace_refines trace,edit_eq]
  have name := (capture_ok formed).1
  have addr := (capture_ok formed).2.1
  simp only [World.edit, name, atRoot, bind, Option.bind]
  rw [← name, assign_eq_write, name]
  cases hit : writeAt (run state edits) root loc value with
  | some next =>
    obtain ⟨kept,rfl⟩ := (write_safety formed).mp hit
    let next := (run state edits).next ⟨path,.assign value⟩
    change some (implement (setRoot world root (some next))) = some updated ↔ _
    rw [Option.some.injEq]
    rw [implement_set]
    exact ⟨fun h => ⟨kept,h.symm⟩,fun h => h.2.symm⟩
  | none =>
    have lost : ¬ ∀ occ ∈ loc.witnesses, transport state edits occ = some occ := by
      intro kept
      have hit' := (write_safety (replacement := value) formed).mpr ⟨kept,rfl⟩
      rw [hit] at hit'; contradiction
    simp [lost]

-- 用实际堆中的出生号表述块运输，而不是给历史模型的定理换名。
def token (machines : Machines) (root : Nat) (occ : Occ) :=
  (machines root).bind (fun state => getSlot occ.path state.slots)
def passage (before after : Machines) (root : Nat) (occ : Occ) : Option Occ :=
  if token before root occ = some occ.stamp ∧ token after root occ = some occ.stamp then some occ else none

theorem trace_token (trace : PositionTrace serial machines world) (found : world root = some state) :
    token machines root occ = state.birth occ.path := by
  simp [token, trace_refines trace, implement, found, (replay_models state).slots]

theorem trace_passage (before : PositionTrace s first w) (after : PositionTrace t last z)
    (source : w root = some state) (target : z root = some (run state edits)) :
    passage first last root occ = blockSurvive state edits occ := by
  simp [passage, trace_token before source, trace_token after target, blockSurvive]

theorem trace_single (before : PositionTrace s first w) (after : PositionTrace t last z)
    (source : w root = some state) (target : z root = some (state.next edit)) :
    passage first last root occ = survive state edit occ :=
  (trace_passage (edits := [edit]) before after source target).trans (block_single ..)

theorem trace_injective (aHit : passage first last root a = some occ) (bHit : passage first last root b = some occ) : a = b := by
  unfold passage at *; split at aHit <;> simp_all

theorem trace_image (hit : passage first last root a = some b) : token first root a = some a.stamp ∧ token last root b = some b.stamp := by
  unfold passage at hit; split at hit <;> simp_all

theorem trace_fresh_birth (before : PositionTrace s first w) (after : PositionTrace t last z)
    (source : w root = some state) (target : z root = some ((run state edits).next edit))
    (old : token first root ⟨path,prior⟩ = some prior) (cut : edge (run state edits) edit path = false)
    (born : token last root ⟨path,fresh⟩ = some fresh) : fresh ≠ prior := by
  rw [trace_token before source] at old; rw [trace_token after target] at born
  exact fresh_ne_past old cut born

theorem trace_compose (before : PositionTrace s first w) (middle : PositionTrace t mid y) (after : PositionTrace u last z)
    (source : w root = some state) (half : y root = some (run state left)) (target : z root = some (run (run state left) right)) :
    passage first last root occ = (passage first mid root occ).bind (passage mid last root) := by
  have full : z root = some (run state (left ++ right)) := by simpa [run,List.foldl_append] using target
  rw [trace_passage before after source full, trace_passage before middle source half]
  simp only [funext (fun occ => trace_passage (occ := occ) middle after half target),block_compose]

private theorem edit_history (found : world root = some state) (hit : World.edit world loc action = some next) :
    ∃ edits, next root = some (run state edits) := by
  cases source : world loc.root <;> simp [World.edit,source] at hit
  rename_i original
  cases changed : editAt original loc.root loc action <;> simp [changed] at hit
  subst next
  by_cases same : root = loc.root
  · subst root; rw [source] at found; cases found
    refine ⟨[⟨loc.path,action⟩],?_⟩
    cases read : resolve state loc.root loc <;> simp [editAt,read] at changed
    cases compiled : compileEdit ⟨loc.path,action⟩ state.value <;> simp [compiled] at changed
    simp [← changed,run]
  · exact ⟨[],by simpa [same,run] using found⟩

private theorem op_history (op : PositionOp α) (found : world root = some state) (hit : op.spec world = some (res,next)) :
    ∃ edits, next root = some (run state edits) := by
  cases op <;> simp [PositionOp.spec, Option.bind_eq_some_iff, Option.map_eq_some_iff] at hit <;>
    first | exact edit_history found hit | obtain ⟨_,_,changed⟩ := hit; exact edit_history found changed
          | exact ⟨[],by simpa [run,show next = world by grind] using found⟩

theorem suffix_history (before : PositionTrace start initial world) (source : world root = some state)
    (suffix : Suffix start initial serial machines) : ∃ spec, PositionTrace serial machines spec ∧
    (spec root = none ∨ ∃ edits, spec root = some (run state edits)) := by
  have old : root < start := by
    by_cases future : start ≤ root
    · have := trace_fresh before future; simp_all
    · omega
  suffices start ≤ serial ∧ ∃ spec, PositionTrace serial machines spec ∧
      (spec root = none ∨ ∃ edits, spec root = some (run state edits)) from this.2
  induction suffix with
  | refl => exact ⟨Nat.le_refl _,_,before,.inr ⟨[],source⟩⟩
  | op prior op hit ih =>
    obtain ⟨le,_,past,localHistory⟩ := ih
    obtain ⟨_,model,after⟩ := trace_step past op hit
    refine ⟨le,_,after,?_⟩
    rcases localHistory with absent | ⟨edits,found⟩
    · exact .inl (op_absent op absent model)
    · obtain ⟨tail,eq⟩ := op_history op found model
      exact .inr ⟨edits ++ tail,by simpa [run,List.foldl_append] using eq⟩
  | @alloc stamp _ prior value ih =>
    obtain ⟨le,_,past,localHistory⟩ := ih
    exact ⟨by omega,_,past.alloc value,by simpa [setRoot,show root ≠ stamp by omega] using localHistory⟩
  | retire prior dead ih =>
    obtain ⟨le,_,past,localHistory⟩ := ih
    refine ⟨le,_,past.retire dead,?_⟩
    by_cases same : root = dead <;> simp_all [setRoot]
  | reserve prior ih => obtain ⟨le,_,past,localHistory⟩ := ih; exact ⟨by omega,_,past.reserve,localHistory⟩

theorem suffix_no_resurrection (before : PositionTrace start initial world)
    (atRoot : world root = some (run state first)) (formed : capture state.birth root path = some loc)
    (member : occ ∈ loc.witnesses) (lost : transport state first occ = none)
    (suffix : Suffix start initial serial machines) : machines.read loc = none := by
  obtain ⟨spec,after,absent | ⟨later,target⟩⟩ := suffix_history before atRoot suffix
  · simp [trace_read after,World.read,(capture_ok formed).1,absent]
  · exact trace_no_resurrection after (by simpa [run,List.foldl_append] using target) formed member lost

theorem trace_formed (before : PositionTrace serial machines world) (source : world root = some state) :
    machines.form root path = capture state.birth root path := by simp [trace_refines before,form_eq,source]

theorem trace_overlap (before : PositionTrace serial machines world) (left right : Loc) :
    (PositionOp.overlap left right).exec machines = (PositionOp.overlap right left).exec machines ∧
    (left.root = right.root → left.rootStamp = right.rootStamp → left.steps <+: right.steps →
      (PositionOp.overlap left right).exec machines = some (true,implement world)) := by
  constructor
  · simp only [PositionOp.exec,overlap_symmetric left right]
  · intro root stamp pre; simp [PositionOp.exec,structural_prefix_overlap root stamp pre,trace_refines before]

end Faux.Core
