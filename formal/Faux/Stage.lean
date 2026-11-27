import Std

namespace Faux.Stage

abbrev Entries := List (Nat × Nat)
abbrev Table (size : Nat) := Fin size → Option Entries

structure Generator (size : Nat) where
  key : Fin size
  ancestors : List (Fin size)
  emit : Table size → Option Entries

def visible (gen : Generator size) (table : Table size) : Table size :=
  fun key => if key ∈ gen.ancestors then table key else none

def proposal (gen : Generator size) (table : Table size) : Option Entries :=
  if (table gen.key).isNone && gen.ancestors.all (fun key => (visible gen table key).isSome)
  then gen.emit (visible gen table) else none

def put (table : Table size) (key : Fin size) (entries : Entries) : Table size :=
  fun index => if index = key then some entries else table index

private theorem unaffected (gen : Generator size) (distinct : gen.key ≠ key)
    (unseen : key ∉ gen.ancestors) : proposal gen (put table key entries) = proposal gen table := by
  have same : visible gen (put table key entries) = visible gen table := by
    funext index; by_cases eq : index = key
    · subst index; simp [visible, unseen]
    · simp [visible, put, eq]
  simp [proposal, same, put, distinct]

def execute (table : Table size) : List (Generator size) → Option (Table size)
  | [] => some table
  | gen :: rest => proposal gen table >>= fun entries => execute (put table gen.key entries) rest

def freeze (table : Table size) : Option Entries := do
  let batches ← (List.finRange size).mapM table
  let entries := batches.flatten
  if (entries.map Prod.fst).Nodup then some (entries.mergeSort (fun left right => left.1 ≤ right.1)) else none

def build (table : Table size) (schedule : List (Generator size)) := execute table schedule >>= freeze

private theorem execute_swap (left right : Generator size) (distinct : left.key ≠ right.key)
    (forward : left.key ∉ right.ancestors) (backward : right.key ∉ left.ancestors) :
    execute table (left :: right :: rest) = execute table (right :: left :: rest) := by
  simp only [execute]
  cases lhs : proposal left table <;> cases rhs : proposal right table <;>
    simp [unaffected right distinct.symm forward, unaffected left distinct backward, lhs, rhs]
  congr 1; funext index; by_cases eq : index = left.key
  · subst index; simp [put, distinct]
  · simp [put, eq]

theorem frozen_swap (left right : Generator size) (distinct : left.key ≠ right.key)
    (forward : left.key ∉ right.ancestors) (backward : right.key ∉ left.ancestors)
    (before after_ : List (Generator size)) (table : Table size) :
    build table (before ++ left :: right :: after_) = build table (before ++ right :: left :: after_) := by
  suffices runs : execute table (before ++ left :: right :: after_) = execute table (before ++ right :: left :: after_) by
    simp [build, runs]
  induction before generalizing table with
  | nil => exact execute_swap left right distinct forward backward
  | cons gen _ ih => simp only [List.cons_append, execute]; cases proposal gen table <;> simp [ih]

end Faux.Stage
