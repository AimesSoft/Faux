import Faux.Scheduler

namespace Faux.B

def savedAfterYield (task : Task) : Task := { task with control := .ret (.data (basic 0)) }

theorem yield_enqueues (evalYield : seg.task.control = .eval .yieldTask env) :
    step ⟨program, .running seg, inputs⟩ = .next (.suspend seg.box) ⟨program, .schedule
      { seg.tx with work := {seg.tx.work with events := seg.tx.work.events ++ seg.box, sleeping := seg.tx.work.sleeping ++ [savedAfterYield seg.task]} }, inputs⟩ := by
  simp [step, runSegment, evalYield, finish, savedAfterYield]

private theorem sleeping_step (src : before.phase.transaction = some old)
    (one : step before = .next obs after_) (dst : after_.phase.transaction = some nextTx) :
    old.work.sleeping <+: nextTx.work.sleeping := by
  obtain ⟨program, phase, inputs⟩ := before
  cases phase <;> simp_all [Phase.transaction]
  case schedule tx =>
    subst tx; cases h : old.jobs with
    | nil => simp [step,h] at one; grind [Phase.transaction]
    | cons job tail => cases job <;> simp [step,h] at one <;> grind [Phase.transaction]
  case running seg =>
    cases h : runSegment program seg <;> simp [step,h,finish] at one <;>
      obtain ⟨rfl,rfl⟩ := one <;> simp_all <;> subst nextTx <;> simp

private theorem sleeping_prefix (path : InFrame before events after_)
    (src : before.phase.transaction = some old) (dst : after_.phase.transaction = some nextTx) :
    old.work.sleeping <+: nextTx.work.sleeping := by
  induction path generalizing old with
  | nil => grind
  | cons one dest _ ih => exact (sleeping_step src one dest).trans (ih dest dst)

theorem yield_to_resume {seg : Segment} (evalYield : seg.task.control = .eval .yieldTask env)
    (suspended : step ⟨program, .running seg, inputs⟩ = .next (.suspend seg.box) afterYield)
    (toCommit : InFrame afterYield firstEvents ⟨program, .schedule ⟨checkpoint,work,[]⟩,inputs⟩)
    (commit : step ⟨program, .schedule ⟨checkpoint,work,[]⟩,inputs⟩ = .next (.commit committed) boundary)
    (pending : inputs.drop 1 = nextInput :: later)
    (beginFrame : step boundary = .next .silent start)
    (toWake : InFrame start events ⟨program, .schedule tx, nextInput :: later⟩)
    (ordinal : (events.map resumed).sum = seg.tx.work.sleeping.length) :
    ∃ rest, tx.checkpoint = committed ∧
      step ⟨program, .schedule tx, nextInput :: later⟩ = .next .resume ⟨program,
        .running ⟨{tx with jobs := rest}, savedAfterYield seg.task, []⟩, nextInput :: later⟩ := by
  rw [yield_enqueues evalYield] at suspended
  cases suspended
  obtain ⟨suffix, eqn⟩ := sleeping_prefix toCommit rfl (nextTx := ⟨checkpoint,work,[]⟩) rfl
  change (seg.tx.work.sleeping ++ [savedAfterYield seg.task]) ++ suffix = work.sleeping at eqn
  simp [step] at commit
  obtain ⟨rfl,rfl⟩ := commit
  have pending' : inputs.tail = nextInput :: later := by simpa using pending
  simp [step,pending'] at beginFrame
  cases beginFrame
  obtain ⟨last, found, ck, jobs, count⟩ := frame_queue toWake rfl
  change some tx = some last at found
  cases found
  obtain ⟨used, joined⟩ := jobs
  change used ++ tx.jobs = work.sleeping.map Job.wake ++ nextInput.map Job.start at joined
  change wakeCount (work.sleeping.map Job.wake ++ nextInput.map Job.start) = _ at count
  rw [← joined, ordinal] at count
  have plus (xs ys : List Job) : wakeCount (xs ++ ys) = wakeCount xs + wakeCount ys := by
    induction xs with
    | nil => simp [wakeCount]
    | cons head tail ih => cases head <;> simp [wakeCount,ih,Nat.add_right_comm]
  rw [plus] at count
  rw [← eqn] at joined
  simp only [List.map_append,List.map_cons,List.append_assoc,List.cons_append,List.nil_append] at joined
  have cut (pre : List Task) (used rest : List Job) (saved : Task) (tail : List Job)
      (jobsEq : used ++ rest = pre.map Job.wake ++ .wake saved :: tail)
      (num : wakeCount used = pre.length) : rest = .wake saved :: tail := by
    induction pre generalizing used with
    | nil => cases used with
             | nil => exact jobsEq
             | cons job more => cases job <;> simp_all [wakeCount]
    | cons task pre ih => cases used with
      | nil => simp [wakeCount] at num
      | cons job more => simp only [List.cons_append,List.map_cons,List.cons.injEq] at jobsEq
                         obtain ⟨rfl,eq⟩ := jobsEq
                         exact ih more eq (by simpa [wakeCount] using num)
  have head := cut _ _ _ _ _ joined (by omega)
  refine ⟨suffix.map Job.wake ++ nextInput.map Job.start, ck, ?_⟩
  simp [step,head]

theorem distinct_resume_ordinals (src : first.phase.transaction = some tx)
    (wake : step first = .next .resume mid) (inside : mid.phase.transaction = some midTx)
    (between : InFrame mid events next) (dst : next.phase.transaction = some nextTx) :
    wakeCount nextTx.jobs < wakeCount tx.jobs := by
  obtain ⟨_,_,pop⟩ := active_step src wake inside
  obtain ⟨last,where_,_,_,count⟩ := frame_queue between inside
  rw [dst] at where_; cases where_; simp [resumed] at pop; omega

end Faux.B
