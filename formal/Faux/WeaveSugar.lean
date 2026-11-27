import Std

namespace Faux.Sugar

inductive Modifier | add (amount : Int) | scale (factor : Int) | atLeast (bound : Int) | atMost (bound : Int)

private def delta : Modifier → Int → Int | .add amount, acc => amount + acc | _, acc => acc
private def factor : Modifier → Int → Int | .scale amount, acc => amount * acc | _, acc => acc
private def floorAt : Modifier → Int → Int | .atLeast bound, acc => max bound acc | _, acc => acc
private def capAt : Modifier → Int → Int | .atMost bound, acc => min bound acc | _, acc => acc

def modify (mods : List Modifier) (value low high : Int) : Option Int :=
  let scaled := (value + mods.foldr delta 0) * mods.foldr factor 1
  let result := mods.foldr capAt (mods.foldr floorAt scaled)
  if low ≤ result ∧ result ≤ high then some result else none

private theorem fold_perm {xs ys : List Modifier} (combine : Modifier → Int → Int)
    (swap : ∀ left right acc, combine left (combine right acc) = combine right (combine left acc))
    (perm : xs.Perm ys) (start : Int) : xs.foldr combine start = ys.foldr combine start := by
  induction perm with
  | nil => rfl
  | cons _ _ ih => simp [ih]
  | swap => exact swap ..
  | trans _ _ first second => exact first.trans second

theorem modify_perm (perm : xs.Perm ys) (value low high : Int) :
    modify xs value low high = modify ys value low high := by
  simp only [modify]
  rw [fold_perm delta (by intro left right acc; cases left <;> cases right <;> simp [delta] <;> omega) perm,
      fold_perm factor (by intro left right acc; cases left <;> cases right <;> simp [factor,Int.mul_left_comm]) perm,
      fold_perm floorAt (by intro left right acc; cases left <;> cases right <;> simp [floorAt] <;> omega) perm,
      fold_perm capAt (by intro left right acc; cases left <;> cases right <;> simp [capAt] <;> omega) perm]

abbrev Branch (Value Result : Type) := Value → Option Result

def selectBranch (old extra : List (Branch Value Result)) (fallback : Value → Option Value)
    (subject : Value) : Value × Option Result :=
  let scan := fun candidate => (old ++ extra).findSome? (fun branch => branch candidate)
  match scan subject with
  | some result => (subject, some result)
  | none => (subject, fallback subject >>= scan)

theorem subject_preserved : (selectBranch old extra fallback subject).1 = subject := by
  simp only [selectBranch]; split <;> rfl

theorem original_wins (hit : old.findSome? (fun branch => branch subject) = some result) :
    selectBranch old extra fallback subject = (subject, some result) := by
  simp [selectBranch, List.findSome?_append, hit]

theorem fallback_retry (miss : (old ++ extra).findSome? (fun branch => branch subject) = none)
    (remap : fallback subject = some candidate) : selectBranch old extra fallback subject =
      (subject, (old ++ extra).findSome? (fun branch => branch candidate)) := by
  simp [selectBranch, miss, remap]

end Faux.Sugar
