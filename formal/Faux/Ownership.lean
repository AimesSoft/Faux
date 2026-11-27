import Faux.Provenance

namespace Faux.B

mutual
def frameCount (name : Nat) : K → Nat
  | .leave saved | .arg _ _ _ _ _ saved => saved.count name
  | .continueWith inner => stackCount name inner
  | _ => 0
def stackCount (name : Nat) : List K → Nat
  | [] => 0
  | frame :: rest => frameCount name frame + stackCount name rest
end

def controlCount (name : Nat) : Control → Nat
  | .invoke _ _ transferred => transferred.count name
  | _ => 0
def taskCount (name : Nat) (task : Task) := task.owned.count name + stackCount name task.stack + controlCount name task.control
def sleepingCount (name : Nat) (store : Store) := (store.sleeping.map (taskCount name)).sum
def jobCount (name : Nat) : Job → Nat | .wake task => taskCount name task | .start _ => 0
def txCount (name : Nat) (tx : Tx) := sleepingCount name tx.work + (tx.jobs.map (jobCount name)).sum

def Unique (phase : Phase) := ∀ name, match phase with
  | .boundary st | .faulted st _ => sleepingCount name st ≤ 1
  | .schedule tx => sleepingCount name tx.checkpoint ≤ 1 ∧ txCount name tx ≤ 1
  | .running seg => sleepingCount name seg.tx.checkpoint ≤ 1 ∧ txCount name seg.tx + taskCount name seg.task ≤ 1

private theorem count_append (name : Nat) (xs ys : List K) : stackCount name (xs ++ ys) =
    stackCount name xs + stackCount name ys := by induction xs <;> simp_all [stackCount,Nat.add_assoc]

private theorem count_handler (hit : stack.dropWhile (!matchesHandler effect ·) = .handler effect' clause env :: outer) :
    stackCount name stack = stackCount name (stack.takeWhile (!matchesHandler effect ·)) + stackCount name outer := by
  have eq : stack.takeWhile (!matchesHandler effect ·) ++ stack.dropWhile (!matchesHandler effect ·) = stack := List.takeWhile_append_dropWhile
  rw [hit] at eq; conv => lhs; rw [← eq,count_append]; simp [stackCount,frameCount]

private theorem count_transfer {owned left : Delta} {key : Nat} (hit : transfer owned key = some left) (name : Nat) :
    left.count name + (if key = name then 1 else 0) = owned.count name := by
  have move := transfer_sound.mp hit; cases move with
  | spend live => by_cases same : key = name
                  · subst key; simp [List.count_erase_self]; have := List.count_pos_iff.mpr live; omega
                  · simp [same,List.count_erase_of_ne,Ne.symm same]

private def Conserves (name : Nat) (before : Task) : Exit → Prop
  | .more task .. | .suspend task => taskCount name task ≤ taskCount name before
  | _ => True

private theorem segment_count (name : Nat) (program : Program) (seg : Segment) :
    Conserves name seg.task (runSegment program seg) := by
  obtain ⟨tx,⟨ctrl,stack,owned⟩,box⟩ := seg
  cases ctrl with
  | eval term env => cases term <;> simp only [runSegment,Id.run,pure] <;> (repeat' split) <;>
                      simp [Conserves,taskCount,controlCount,stackCount,frameCount]
  | ret arg =>
    cases stack with
    | nil => cases arg <;> trivial
    | cons frame tail => cases frame <;> simp only [runSegment,Id.run,pure] <;> (repeat' split) <;>
                           simp [Conserves,taskCount,controlCount,stackCount,frameCount,count_append] <;>
                           first | omega | (have trans := count_transfer (owned := owned) (by assumption) name; simp_all [List.count_cons]; grind)
  | invoke fn args moves =>
    simp only [runSegment,Id.run,pure]; repeat' split
    all_goals simp [Conserves,taskCount,controlCount,stackCount,frameCount,count_append] <;> first | omega | skip
    all_goals rename_i hit; have splitCount := count_handler (name := name) hit; omega

theorem unique_step (inv : Unique c.phase) (one : step c = .next obs after_) : Unique after_.phase := by
  intro name; specialize inv name
  obtain ⟨program,phase,inputs⟩ := c
  cases phase with
  | faulted => contradiction
  | boundary store =>
    cases inputs <;> simp [step] at one
    obtain ⟨rfl,rfl⟩ := one
    have zero (terms : List Term) : (terms.map fun _ => (0 : Nat)).sum = 0 := by induction terms <;> simp_all
    simpa [txCount,sleepingCount,List.map_map,Function.comp_def,jobCount,zero] using And.intro inv inv
  | schedule tx =>
    cases h : tx.jobs with
    | nil => simp [step,h] at one; obtain ⟨rfl,rfl⟩ := one; simpa [txCount,h,sleepingCount] using inv.2
    | cons job rest => cases job <;> simp [step,h] at one <;> obtain ⟨rfl,rfl⟩ := one <;>
                        simp_all [txCount,jobCount,taskCount,controlCount,stackCount] <;> omega
  | running seg =>
    have count := segment_count name program seg
    cases h : runSegment program seg <;> rw [h] at count <;> simp [step,h,finish] at one <;> obtain ⟨rfl,rfl⟩ := one <;>
      simp_all [Conserves,txCount,sleepingCount] <;> omega

def QueueInv (c : Config) := ∀ tx, c.phase.transaction = some tx → ∃ starts : List Term,
    tx.jobs <:+ tx.checkpoint.sleeping.map Job.wake ++ starts.map Job.start

theorem queue_step (src : QueueInv c) (one : step c = .next obs after_) : QueueInv after_ := by
  intro tx dst
  cases active : c.phase.transaction with
  | some old => obtain ⟨starts,oldJobs⟩ := src _ active
                obtain ⟨ck,jobs,_⟩ := active_step active one dst
                exact ⟨starts,ck ▸ jobs.trans oldJobs⟩
  | none => obtain ⟨program,phase,inputs⟩ := c
            cases phase <;> simp_all [Phase.transaction,step]
            cases inputs <;> simp_all
            obtain ⟨rfl,rfl⟩ := one; cases dst; exact ⟨_,List.suffix_refl _⟩

def Inv (config : Config) := Tracked config.phase ∧ Unique config.phase ∧ QueueInv config

theorem inv_initial (program : Program) (val : Val) (inputs : List (List Term)) :
    Inv ⟨program,.boundary ⟨.init val,[],[],0⟩,inputs⟩ := ⟨initial_tracked _,fun _ => by simp [sleepingCount],by simp [QueueInv,Phase.transaction]⟩

theorem inv_step (inv : Inv c) (one : step c = .next obs after_) : Inv after_ := by
  refine ⟨?_,unique_step inv.2.1 one,queue_step inv.2.2 one⟩
  have lift {saved active} (tracked : AtLogs saved active c.phase) : Tracked after_.phase := by
    obtain ⟨_,_,_,dst⟩ := lift_step tracked one; exact atLogs_tracked dst
  obtain ⟨tracked,_⟩ := inv
  generalize phase : c.phase = p at tracked
  cases tracked with
  | @boundary log st src => apply lift (saved := log) (active := log); rw [phase]; exact ⟨rfl,src⟩
  | @faulted log st _ src => apply lift (saved := log) (active := log); rw [phase]; exact ⟨rfl,src⟩
  | @running saved active seg src task => apply lift (saved := saved) (active := active); rw [phase]; exact ⟨src,task⟩
  | @schedule saved active tx src => apply lift (saved := saved) (active := active); rw [phase]; exact src

theorem inv_trace (inv : Inv c) (path : Trace n c events last) : Inv last := by
  induction path with
  | zero => exact inv
  | cons one _ ih => exact ih (inv_step inv one)

inductive ReadSite : Task → Loc → Prop where
  | read : ReadSite ⟨.invoke .read [.loc place] moves,stack,owned⟩ place
  | tryRead : ReadSite ⟨.invoke .tryRead [.loc place] moves,stack,owned⟩ place
  | project : ReadSite ⟨.invoke (.project part) [.loc place] moves,stack,owned⟩ place
  | snapshot : ReadSite ⟨.ret (.loc place),.arg fn .value rest env rev moves :: tail,owned⟩ place

inductive EditSite : Task → Loc → Action → Prop where
  | write : EditSite ⟨.invoke .write [.loc place,.data val] moves,stack,owned⟩ place (.assign val)
  | edit : EditSite ⟨.invoke (.edit action) [.loc place] moves,stack,owned⟩ place action

theorem machine_read_safety (inv : Inv ⟨program,.running seg,inputs⟩) (site : ReadSite seg.task loc)
    (ok : seg.tx.work.heap.resolve 0 loc = some val) : ∃ state edits,
    capture state.birth 0 loc.path = some loc ∧ Models seg.tx.work.heap (run state edits) ∧
    (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧ view loc.path (run state edits).value = val := by
  apply tracked_read inv.1 _ ok
  generalize eq : seg.task = task at site ⊢; cases site <;> simp [Task.places,Control.places,envPlaces,Arg.places]

theorem machine_edit_safety (inv : Inv ⟨program,.running seg,inputs⟩) (site : EditSite seg.task loc action)
    (ok : seg.tx.work.heap.checkedApply 0 loc action = some updated) : ∃ state edits,
    capture state.birth 0 loc.path = some loc ∧ Models seg.tx.work.heap (run state edits) ∧
    (∀ occ ∈ loc.witnesses, transport state edits occ = some occ) ∧ Models updated ((run state edits).next ⟨loc.path,action⟩) := by
  apply tracked_edit inv.1 _ ok
  generalize eq : seg.task = task at site ⊢; cases site <;> simp [Task.places,Control.places,envPlaces,Arg.places]

end Faux.B
