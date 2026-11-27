import Faux.Scheduler

namespace Faux.B

def Arg.places : Arg → List Loc | .loc place => [place] | _ => []
def envPlaces (env : Env) := env.flatMap Arg.places

mutual
def K.places : K → List Loc
  | .bind _ env | .branch _ _ env | .callee _ env | .handler _ _ env => envPlaces env
  | .arg _ _ _ env rev _ => envPlaces env ++ envPlaces rev
  | .continueWith inner => stackPlaces inner
  | .leave _ => []
def stackPlaces : List K → List Loc
  | [] => []
  | frame :: tail => frame.places ++ stackPlaces tail
end

def Control.places : Control → List Loc
  | .eval _ env | .invoke _ env _ => envPlaces env
  | .ret arg => arg.places
def Task.places (task : Task) := task.control.places ++ stackPlaces task.stack

private theorem stack_append (left right : List K) : stackPlaces (left ++ right) =
    stackPlaces left ++ stackPlaces right := by
  induction left <;> simp_all [stackPlaces,List.append_assoc]

inductive Log where
  | init (val : Val)
  | form (before : Log) (path : Path) (loc : Loc)
  | edit (before : Log) (edit : Edit)

def Log.state : Log → State
  | .init val => .initial val
  | .form before .. => before.state
  | .edit before change => before.state.next change

inductive Origin : Log → Loc → Prop where
  | here (formed : capture before.state.birth 0 path = some loc) : Origin (.form before path loc) loc
  | form : Origin before loc → Origin (.form before path other) loc
  | edit : Origin before loc → Origin (.edit before edit) loc

theorem origin_transport (origin : Origin log loc) : ∃ state edits,
    capture state.birth 0 loc.path = some loc ∧ run state edits = log.state := by
  induction origin with
  | here formed => exact ⟨_,[],(capture_ok formed).2.1 ▸ formed,rfl⟩
  | form _ ih => exact ih
  | @edit before place change _ ih => obtain ⟨state,edits,form,eq⟩ := ih
                                      exact ⟨state,edits ++ [change],form,by simp [run,List.foldl_append,Log.state,← eq]⟩

def Tracks (log : Log) (places : List Loc) := ∀ loc ∈ places, Origin log loc

private theorem tracks_append : Tracks log (xs ++ ys) ↔ Tracks log xs ∧ Tracks log ys := by
  simp [Tracks]; grind

private theorem split_handler (has : Tracks log (stackPlaces stack)) (found :
    stack.dropWhile (!matchesHandler name ·) = .handler allowed clause env :: outer) :
    Tracks log (envPlaces env) ∧ Tracks log (stackPlaces (stack.takeWhile (!matchesHandler name ·))) ∧
    Tracks log (stackPlaces outer) := by
  have eq : stack.takeWhile (!matchesHandler name ·) ++ stack.dropWhile (!matchesHandler name ·) = stack := List.takeWhile_append_dropWhile
  rw [found] at eq; rw [← eq,stack_append] at has
  simp only [stackPlaces,K.places,tracks_append] at has; grind

private theorem from_env {env : Env} {i : Nat} {arg : Arg} (has : Tracks log (envPlaces env)) (found : env[i]? = some arg) :
    Tracks log arg.places := by
  intro place mem; exact has _ (List.mem_flatMap.mpr ⟨arg,List.mem_of_getElem? found,mem⟩)

private theorem root_origin (model : Models heap log.state)
    (hit : capture (fun path => getSlot path heap.slots) 0 path = some place) :
    Origin (.form log path place) place := .here (by rwa [← funext model.slots])

private theorem edited_heap (model : Models heap log.state) (hit : heap.checkedApply 0 loc action = some updated) :
    Models updated (.edit log ⟨loc.path,action⟩ : Log).state := by
  cases hr : heap.resolve 0 loc <;> simp [Exec.checkedApply,hr] at hit
  cases hc : compileEdit ⟨loc.path,action⟩ heap.value <;> simp [hc] at hit
  subst updated; exact apply_models model _

def Job.places : Job → List Loc | .wake task => task.places | .start _ => []
def Store.places (store : Store) := store.sleeping.flatMap Task.places
def Tx.places (tx : Tx) := tx.work.places ++ tx.jobs.flatMap Job.places

def StoreTracked (log : Log) (store : Store) := Models store.heap log.state ∧ Tracks log store.places
def TxTracked (saved active : Log) (tx : Tx) := StoreTracked saved tx.checkpoint ∧
  Models tx.work.heap active.state ∧ Tracks active tx.places

inductive Movement (ctrl : Control) (before : Log) : Log → Prop where
  | same : Movement ctrl before before
  | root (evaluated : ctrl = .eval .root env) (hit : capture before.state.birth 0 [] = some place) :
    Movement ctrl before (.form before [] place)
  | project (called : ctrl = .invoke (.project part) [.loc base] moves)
      (hit : capture before.state.birth 0 (base.path ++ [part]) = some place) :
    Movement ctrl before (.form before (base.path ++ [part]) place)
  | write (called : ctrl = .invoke .write [.loc base,.data val] moves) :
    Movement ctrl before (.edit before ⟨base.path,.assign val⟩)
  | edit (called : ctrl = .invoke (.edit action) [.loc base] moves) :
    Movement ctrl before (.edit before ⟨base.path,action⟩)

private theorem movement_tracks (move : Movement ctrl before after_) (has : Tracks before places) :
    Tracks after_ places := by
  intro place mem; cases move <;> first | exact has _ mem | exact .form (has _ mem) | exact .edit (has _ mem)

private def ExitTracked (ctrl : Control) (log : Log) : Exit → Prop
  | .more task heap _ => ∃ nextLog, Movement ctrl log nextLog ∧ Models heap nextLog.state ∧ Tracks nextLog task.places
  | .suspend task => Tracks log task.places
  | _ => True

private theorem same_more (model : Models heap log.state) (has : Tracks log task.places) :
    ExitTracked ctrl log (.more task heap box) := ⟨_,.same,model,has⟩

private theorem tracks_nil : Tracks log [] := by simp [Tracks]
private theorem tracks_single : Tracks log [place] ↔ Origin log place := by simp [Tracks]

private theorem reverse_places : List.reverse ∘ Arg.places = Arg.places := by funext a; cases a <;> rfl

private theorem segment_tracked (model : Models seg.tx.work.heap log.state)
    (has : Tracks log seg.task.places) : ExitTracked seg.task.control log (runSegment program seg) := by
  obtain ⟨tx,⟨ctrl,stack,owned⟩,box⟩ := seg
  simp only [Task.places,tracks_append] at has
  obtain ⟨argsOK,stackOK⟩ := has
  cases ctrl with
  | eval term env =>
    cases term <;> simp only [runSegment,Id.run,pure] <;> (repeat' split)
    all_goals try
      rename_i place hit
      have formed := root_origin model hit
      refine ⟨_, Movement.root rfl (by rwa [← funext model.slots]), model, ?_⟩
      simp only [Task.places,Control.places,Arg.places,tracks_append,tracks_single]
      exact ⟨formed,fun l mem => .form (stackOK l mem)⟩
    all_goals first | trivial | apply same_more model | skip
    all_goals simp_all [Task.places,Control.places,stackPlaces,K.places,Arg.places,tracks_append]
    all_goals apply from_env <;> assumption
  | ret arg =>
    cases stack with
    | nil => cases arg <;> trivial
    | cons frame tail =>
      cases frame <;> simp only [runSegment,Id.run,pure] <;> (repeat' split) <;>
        first | trivial | apply same_more model
      all_goals simp_all [Task.places,Control.places,stackPlaces,K.places,Arg.places,tracks_append,tracks_nil,envPlaces,stack_append,List.flatMap_reverse,List.flatMap_cons]
      all_goals simp_all [reverse_places,Tracks]; grind
  | invoke fn args moves =>
    simp only [runSegment,Id.run,pure]; repeat' split
    all_goals first | trivial | skip
    all_goals try (apply same_more model; solve | simp_all [Task.places,Control.places,K.places,stackPlaces,tracks_append,Arg.places])
    all_goals rename_i hit
    all_goals first
      | have form := project_captured hit
        refine ⟨_,Movement.project rfl (by simpa only [← funext model.slots] using form),model,?_⟩
        simp only [Task.places,Control.places,Arg.places,tracks_append,tracks_single]
        exact ⟨root_origin model form,fun l mem => .form (stackOK l mem)⟩
      | have model' := edited_heap model hit
        refine ⟨_,?_,model',fun l mem => .edit (stackOK l mem)⟩
        first | exact .write rfl | exact .edit rfl
      | obtain ⟨envOK,innerOK,outerOK⟩ := split_handler stackOK hit
        apply same_more model
        simp_all [Task.places,Control.places,stackPlaces,K.places,stack_append,tracks_append,envPlaces,Arg.places]

inductive Tracked : Phase → Prop where
  | boundary : StoreTracked log store → Tracked (.boundary store)
  | faulted : StoreTracked log store → Tracked (.faulted store reason)
  | schedule : TxTracked saved active tx → Tracked (.schedule tx)
  | running : TxTracked saved active seg.tx → Tracks active seg.task.places → Tracked (.running seg)

theorem initial_tracked (val : Val) : Tracked (.boundary ⟨.init val,[],[],0⟩) :=
  .boundary (log := .init val) ⟨init_models val,by simp [Tracks,Store.places]⟩

def AtLogs (saved active : Log) : Phase → Prop
  | .boundary st | .faulted st _ => saved = active ∧ StoreTracked saved st
  | .schedule tx => TxTracked saved active tx
  | .running seg => TxTracked saved active seg.tx ∧ Tracks active seg.task.places

def Follows (saved active saved' active' : Log) (src dst : Phase) : Prop :=
  match src,dst with
  | .running seg,.running _ => saved' = saved ∧ Movement seg.task.control active active'
  | .running _,.faulted .. => saved' = saved ∧ active' = saved
  | .schedule _,.boundary _ => saved' = active ∧ active' = active
  | _,_ => saved' = saved ∧ active' = active

theorem lift_step (tracked : AtLogs saved active c.phase) (one : step c = .next obs after_) :
    ∃ saved' active', Follows saved active saved' active' c.phase after_.phase ∧ AtLogs saved' active' after_.phase := by
  obtain ⟨program,phase,inputs⟩ := c
  cases phase with
  | faulted => contradiction
  | boundary store =>
    obtain ⟨rfl,model,places⟩ := tracked
    cases inputs <;> simp [step] at one
    obtain ⟨rfl,rfl⟩ := one
    refine ⟨_,_,⟨rfl,rfl⟩,⟨model,places⟩,model,?_⟩
    simpa [Tracks,Tx.places,Store.places,Job.places,List.flatMap_map,Function.comp_def] using places
  | schedule tx =>
    obtain ⟨check,model,places⟩ := tracked
    cases h : tx.jobs with
    | nil => simp [step,h] at one; obtain ⟨rfl,rfl⟩ := one
             exact ⟨_,_,⟨rfl,rfl⟩,rfl,model,by simpa [Tx.places,h,Store.places] using places⟩
    | cons job tail =>
      cases job <;> simp [step,h] at one <;> obtain ⟨rfl,rfl⟩ := one <;>
        refine ⟨_,_,⟨rfl,rfl⟩,⟨check,model,?_⟩,?_⟩ <;>
        simp_all [Tx.places,tracks_append,Job.places,Task.places,Control.places,envPlaces,stackPlaces,tracks_nil]
  | running seg =>
    obtain ⟨⟨check,model,places⟩,task⟩ := tracked
    have exit := segment_tracked (program := program) model task
    cases h : runSegment program seg <;> rw [h] at exit <;> simp [step,h,finish] at one <;> obtain ⟨rfl,rfl⟩ := one
    case more => obtain ⟨nextLog,move,model',task'⟩ := exit
                 exact ⟨_,_,⟨rfl,move⟩,⟨check,model',movement_tracks move places⟩,task'⟩
    case fault => exact ⟨_,_,⟨rfl,rfl⟩,rfl,check⟩
    case done => exact ⟨_,_,⟨rfl,rfl⟩,check,model,places⟩
    case suspend => refine ⟨_,_,⟨rfl,rfl⟩,check,model,?_⟩
                    simp_all [Tx.places,Store.places,tracks_append,ExitTracked]

inductive RetainedTrace : Log → Log → Config → List Obs → Log → Log → Config → Prop where
  | nil : RetainedTrace saved active c [] saved active c
  | cons : step c = .next obs mid → Follows saved active saved' active' c.phase mid.phase →
    RetainedTrace saved' active' mid tail finalSaved finalActive last →
    RetainedTrace saved active c (obs :: tail) finalSaved finalActive last

theorem lift_trace (path : Trace n c events last) (start : AtLogs saved active c.phase) :
    ∃ finalSaved finalActive, RetainedTrace saved active c events finalSaved finalActive last ∧
    AtLogs finalSaved finalActive last.phase := by
  induction path generalizing saved active with
  | zero => exact ⟨_,_,.nil,start⟩
  | cons one _ ih => obtain ⟨_,_,move,mid⟩ := lift_step start one
                     obtain ⟨_,_,tail,dst⟩ := ih mid; exact ⟨_,_,.cons one move tail,dst⟩

theorem atLogs_tracked (h : AtLogs saved active phase) : Tracked phase := by
  cases phase with
  | boundary _ => exact .boundary h.2
  | faulted _ _ => exact .faulted h.2
  | schedule _ => exact .schedule h
  | running _ => exact .running h.1 h.2

theorem from_initial (path : Trace n ⟨program,.boundary ⟨.init val,[],[],0⟩,inputs⟩ events last) :
    ∃ saved active, RetainedTrace (.init val) (.init val) ⟨program,.boundary ⟨.init val,[],[],0⟩,inputs⟩ events saved active last ∧ AtLogs saved active last.phase :=
  lift_trace path (saved := .init val) (active := .init val) ⟨rfl,init_models val,by simp [Tracks,Store.places]⟩

theorem tracked_read (inv : Tracked (.running seg)) (live : loc ∈ seg.task.places)
    (ok : seg.tx.work.heap.resolve 0 loc = some val) : ∃ state edits,
    capture state.birth 0 loc.path = some loc ∧ Models seg.tx.work.heap (run state edits) ∧
    (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧ view loc.path (run state edits).value = val := by
  cases inv with | running tx task =>
    obtain ⟨state,edits,form,eq⟩ := origin_transport (task _ live)
    have model := eq ▸ tx.2.1
    exact ⟨_,_,form,model,(exec_read_safety form model).mp ok⟩

theorem tracked_edit (inv : Tracked (.running seg)) (live : loc ∈ seg.task.places)
    (ok : seg.tx.work.heap.checkedApply 0 loc action = some updated) : ∃ state edits,
    capture state.birth 0 loc.path = some loc ∧ Models seg.tx.work.heap (run state edits) ∧
    (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧
    Models updated ((run state edits).next ⟨loc.path,action⟩) := by
  cases inv with | running tx task =>
    obtain ⟨state,edits,form,eq⟩ := origin_transport (task _ live)
    have model := eq ▸ tx.2.1
    exact ⟨_,_,form,model,exec_edit_safety form model ok⟩

end Faux.B
