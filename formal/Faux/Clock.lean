import Faux.Value

namespace Faux
abbrev Book := List (Path × Nat)

def peak (test : Path → Bool) : Book → Nat
  | [] => 0
  | (path, val) :: tail => max (if test path then val else 0) (peak test tail)

theorem peak_le {test : Path → Bool} {book : Book} {bound : Nat} : peak test book ≤ bound ↔
    ∀ entry ∈ book, test entry.1 = true → entry.2 ≤ bound := by
  induction book with
  | nil => simp [peak]
  | cons head tail ih => obtain ⟨path, val⟩ := head; cases h : test path <;> simp [peak, h, Nat.max_le, ih]

def within (zone path : Path) := decide (zone <+: path)
def related (zone path : Path) := within zone path || within path zone
def level (book : Book) (path : Path) := peak (fun owner => within owner path) book
def bump (book : Book) (zone : Path) : Book :=
  (zone, peak (related zone) book + 1) :: book.filter (fun entry => !within zone entry.1)
def advance (book : Book) (zone : Option Path) : Book := zone.elim book (bump book)

theorem level_strict (inside : zone <+: path) : level book path < level (bump book zone) path := by
  have le : level book path ≤ peak (related zone) book := by
    apply peak_le.mpr; intro entry mem selected
    have pre : entry.1 <+: path := of_decide_eq_true selected
    have comparable := List.prefix_or_prefix_of_prefix inside pre
    apply (peak_le.mp (Nat.le_refl (peak (related zone) book))) entry mem
    simpa [related, within] using comparable
  simp [level, bump, peak, within, inside] at *; omega

theorem level_outside (outside : ¬ zone <+: path) : level (bump book zone) path = level book path := by
  simp [level, bump, peak, within, outside]
  induction book with
  | nil => rfl
  | cons head tail ih =>
    obtain ⟨addr, val⟩ := head
    by_cases removed : zone <+: addr
    · have unrelated : ¬ addr <+: path := fun pre => outside (removed.trans pre)
      simpa [removed, unrelated, peak] using ih
    · simp [removed, peak, ih]

theorem level_mono (book : Book) (region : Option Path) (path : Path) :
    level book path ≤ level (advance book region) path := by
  cases region with
  | none => exact Nat.le_refl _
  | some zone => by_cases pre : zone <+: path
                 · exact Nat.le_of_lt (level_strict pre)
                 · exact Nat.le_of_eq (level_outside pre).symm

end Faux
