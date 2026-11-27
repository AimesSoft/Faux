import Faux.Machine

namespace Faux.B

def Phase.transaction : Phase → Option Tx
  | .running seg => some seg.tx | .schedule tx => some tx | _ => none

def wakeCount : List Job → Nat
  | [] => 0 | .wake _ :: rest => wakeCount rest + 1 | .start _ :: rest => wakeCount rest

def resumed : Obs → Nat | .resume => 1 | _ => 0

theorem active_step (src : before.phase.transaction = some old)
    (one : step before = .next obs after_) (dst : after_.phase.transaction = some nextTx) :
    nextTx.checkpoint = old.checkpoint ∧ nextTx.jobs <:+ old.jobs ∧
    wakeCount old.jobs = resumed obs + wakeCount nextTx.jobs := by
  obtain ⟨program, phase, inputs⟩ := before
  cases phase <;> simp_all [Phase.transaction]
  case schedule tx =>
    obtain ⟨checkpoint, work, jobs⟩ := old
    subst tx
    cases jobs with
    | nil => simp [step] at one; obtain ⟨rfl,rfl⟩ := one; contradiction
    | cons head tail => cases head <;> simp [step] at one <;> obtain ⟨rfl,rfl⟩ := one <;>
        simp at dst <;> subst nextTx <;> simp [wakeCount, resumed, Nat.add_comm]
  case running segment =>
    cases h : runSegment program segment <;> simp [step, h, finish] at one <;>
      obtain ⟨rfl,rfl⟩ := one <;> simp at dst <;>
      subst nextTx <;> subst old <;> simp [resumed]

inductive InFrame : Config → List Obs → Config → Prop where
  | nil : InFrame c [] c
  | cons : step c = .next obs mid → mid.phase.transaction = some tx → InFrame mid tail last →
      InFrame c (obs :: tail) last

theorem frame_queue (path : InFrame before events after_) (src : before.phase.transaction = some old) :
    ∃ finalTx, after_.phase.transaction = some finalTx ∧ finalTx.checkpoint = old.checkpoint ∧
      finalTx.jobs <:+ old.jobs ∧ wakeCount old.jobs = (events.map resumed).sum + wakeCount finalTx.jobs := by
  induction path generalizing old with
  | nil => exact ⟨old, src, rfl, List.suffix_refl _, by simp⟩
  | cons one dest _ ih =>
    obtain ⟨check, suffix, count⟩ := active_step src one dest
    obtain ⟨last, found, check', suffix', count'⟩ := ih dest
    refine ⟨last, found, check'.trans check, suffix'.trans suffix, ?_⟩
    simp only [List.map_cons,List.sum_cons]; omega

theorem begin_next_frame (program : Program) (store : Store) (input : List Term) (tail : List (List Term)) :
    step ⟨program, .boundary store, input :: tail⟩ = .next .silent ⟨program,
      .schedule ⟨store, { store with sleeping := [] }, store.sleeping.map Job.wake ++ input.map Job.start⟩,
      input :: tail⟩ := rfl

theorem whole_frame_rollback (src : before.phase.transaction = some firstTx)
    (prefixRun : InFrame before events ⟨program, .running seg, pending⟩)
    (hit : step ⟨program, .running seg, pending⟩ = .next (.fault reason) after_) :
    after_ = ⟨program, .faulted firstTx.checkpoint reason, pending⟩ := by
  obtain ⟨last, found, same, _⟩ := frame_queue prefixRun src
  change some seg.tx = some last at found
  cases found
  exact (rollback_exact hit).trans (by rw [same])

end Faux.B
