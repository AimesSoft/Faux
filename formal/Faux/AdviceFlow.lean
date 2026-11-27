import Faux.WeaveTyping

namespace Faux.B.W

theorem walk_bound (walk : Walk p n c) (ok : exactCount p = some k) : n ≤ k ∧ (c = true → n = k) := by
  induction walk generalizing k with
  | stop => simp
  | done => simp_all [exactCount]
  | enter _ ih => simp [exactCount] at ok; obtain ⟨m,h,rfl⟩ := ok; simpa using ih h
  | yes _ ih => simp only [exactCount] at ok; split at ok <;> first | exact ih ok | contradiction
  | no _ ih => simp only [exactCount] at ok; split at ok <;> first | exact ih (by grind) | contradiction

theorem linear_sound (ok : linear body) (walk : Walk (body.paths .done) n completed) :
    n ≤ 1 ∧ (completed = true → n = 1) := walk_bound walk (by simpa [linear] using ok)

def consumes (key : Nat) : Flow := fun x y => MoveArg x key y
theorem next_twice_rejected (unique : pre.Nodup) :
    ¬ Local ctx self (consumes key) d (.bind .next .next) pre post := by
  intro h; cases h with | bind first second =>
    cases first with | next moved => cases second with | next again =>
      have firstResult := no_second_transfer unique moved
      have secondResult := transfer_sound.mpr again
      rw [firstResult] at secondResult; contradiction

theorem zero_one_many : Local ctx self (consumes key) d (replace n) delta delta ∧
    Local ctx self (consumes key) d .next [key] [] ∧
    Local ctx self (fun x y => x = y) d (.bind .next .next) delta delta :=
  ⟨.num,.next (transfer_sound.mp (by simp [transfer])),.bind (.next rfl) (.next rfl)⟩

end Faux.B.W
