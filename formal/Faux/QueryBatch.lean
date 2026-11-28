import Std

namespace Faux.QueryBatch

structure Row (Cell : Type) where
  entity : Nat
  cells : Cell

structure Site where
  owner : String
  node : String
  path : List String
  operation : Nat
  deriving DecidableEq

structure Fault where
  kind : String
  site : Site
  entity : Nat
  rowIndex : Nat
  deriving DecidableEq

structure Kernel (Shared Cell : Type) where
  lane : Shared → Row Cell → Except (String × Site) (Cell × Int)
  chargeSite : Site
  sumSite : Site
  lower : Int
  upper : Int

structure State (Cell : Type) where
  writes : List (Row Cell)
  total : Int
  fuel : Nat
  charged : Nat

abbrev Run := Except (Fault × Nat)

variable {Shared Cell : Type} (kernel : Kernel Shared Cell) (shared : Shared)

def fits (number : Int) := kernel.lower ≤ number && number ≤ kernel.upper

def step (row : Row Cell) (state : State Cell) : Run (State Cell) := do
  let rowIndex := state.writes.length
  if state.fuel == 0 then throw (⟨"fuel-exhausted",kernel.chargeSite,row.entity,rowIndex⟩,state.charged)
  let paid := state.charged + 1
  let (cells,delta) ← (kernel.lane shared row).mapError fun (kind,site) => (⟨kind,site,row.entity,rowIndex⟩,paid)
  let total := state.total + delta
  unless fits kernel total do throw (⟨"overflow",kernel.sumSite,row.entity,rowIndex⟩,paid)
  return ⟨⟨row.entity,cells⟩ :: state.writes,total,state.fuel-1,paid⟩

def serial : List (Row Cell) → State Cell → Run (State Cell)
  | [], state => .ok state
  | row :: rest, state => step kernel shared row state >>= serial rest

def column (row : Row Cell) : Option (Row Cell × Int) := do
  let (cells,delta) ← (kernel.lane shared row).toOption
  return (⟨row.entity,cells⟩,delta)

def prefixSum : Int → List Int → Option Int
  | total, [] => some total
  | total, delta :: rest => if fits kernel (total+delta) then prefixSum (total+delta) rest else none

theorem prefixSum_checked (total : Int) (deltas : List Int) :
    prefixSum kernel total deltas = some result ↔ result = total + deltas.sum ∧
    ∀ pre last tail, deltas = pre ++ last :: tail → fits kernel (total + pre.sum + last) = true := by
  induction deltas generalizing total with
  | nil => simp [prefixSum]; exact eq_comm
  | cons delta rest ih =>
    simp only [prefixSum, List.sum_cons, ← Int.add_assoc]
    constructor
    · intro ready
      split at ready <;> try contradiction
      rename_i first
      obtain ⟨final,checked⟩ := (ih _).mp ready
      refine ⟨final,?_⟩
      intro pre last tail parts
      cases pre with
      | nil => cases parts; simpa using first
      | cons head pre => cases parts; simpa [Int.add_assoc] using checked pre last tail rfl
    · rintro ⟨final,checked⟩
      have first := checked [] delta rest rfl
      simp at first
      simp only [first, ite_true]
      apply (ih _).mpr
      refine ⟨final,?_⟩
      intro pre last tail parts
      simpa [Int.add_assoc] using checked (delta :: pre) last tail (by simp [parts])

def fast (rows : List (Row Cell)) (state : State Cell) : Option (State Cell) := do
  guard (rows.length ≤ state.fuel)
  let lanes ← rows.mapM (column kernel shared)
  let total ← prefixSum kernel state.total (lanes.map Prod.snd)
  return ⟨(lanes.map Prod.fst).reverse ++ state.writes,total,state.fuel-rows.length,state.charged+rows.length⟩

private theorem columns_sound (rows : List (Row Cell)) (state : State Cell)
    (fuel : rows.length ≤ state.fuel) (columns : rows.mapM (column kernel shared) = some lanes)
    (sum : prefixSum kernel state.total (lanes.map Prod.snd) = some total) :
    serial kernel shared rows state = .ok ⟨(lanes.map Prod.fst).reverse ++ state.writes,total,
      state.fuel-rows.length,state.charged+rows.length⟩ := by
  induction rows generalizing state lanes with
  | nil => simp at columns; subst lanes; cases sum; simp [serial]
  | cons row rest ih =>
    cases lane : kernel.lane shared row with
    | error msg => simp [List.mapM_cons,column,lane,Except.toOption] at columns
    | ok pair =>
      obtain ⟨cells,delta⟩ := pair
      cases tailEq : rest.mapM (column kernel shared) with
      | none => simp [List.mapM_cons,column,lane,tailEq,Except.toOption] at columns
      | some outputs =>
        simp [List.mapM_cons,column,lane,tailEq,Except.toOption] at columns
        subst lanes
        simp only [List.map_cons,prefixSum] at sum
        split at sum <;> try contradiction
        rename_i within
        have positive : (state.fuel == 0) = false := by simp_all; omega
        let next : State Cell := ⟨⟨row.entity,cells⟩::state.writes,state.total+delta,state.fuel-1,state.charged+1⟩
        have enough : rest.length ≤ next.fuel := by dsimp [next]; simp at fuel; omega
        have eqn := ih next enough tailEq sum
        simpa [serial,step,positive,lane,within, Except.mapError, Bind.bind, Except.bind,pure,Except.pure,
          next,List.append_assoc,Nat.sub_sub,Nat.add_comm,Nat.add_left_comm,Nat.add_assoc] using eqn

def batch (rows : List (Row Cell)) (state : State Cell) : Run (State Cell) :=
  match fast kernel shared rows state with
  | some final => .ok final
  | none => serial kernel shared rows state

theorem batch_eq (rows : List (Row Cell)) (state : State Cell) :
    batch kernel shared rows state = serial kernel shared rows state := by
  unfold batch fast
  by_cases fuel : rows.length ≤ state.fuel <;> simp [fuel,guard] <;> try rfl
  cases columns : rows.mapM (column kernel shared) with
  | none => rfl
  | some lanes =>
    cases sum : prefixSum kernel state.total (lanes.map Prod.snd) with
    | none => simp [sum]
    | some total => simpa [sum] using (columns_sound kernel shared rows state fuel columns sum).symm

def batches : List (List (Row Cell)) → State Cell → Run (State Cell)
  | [], state => .ok state
  | group :: rest, state => batch kernel shared group state >>= batches rest

private theorem serial_append (before after : List (Row Cell)) (state : State Cell) :
    serial kernel shared (before ++ after) state = (serial kernel shared before state >>= serial kernel shared after) := by
  induction before generalizing state with
  | nil => rfl
  | cons row rest ih => simp [serial,bind_assoc]; rw [funext ih]

theorem any_partition {groups : List (List (Row Cell))} (cuts : groups.flatten = rows) (state : State Cell) :
    batches kernel shared groups state = serial kernel shared rows state := by
  subst rows
  induction groups generalizing state with
  | nil => rfl
  | cons group rest ih => simp [batches,batch_eq,List.flatten_cons,serial_append]; rw [funext ih]

def publish (checkpoint : List (Row Cell) × Int) : Run (State Cell) → (List (Row Cell) × Int) × Option Fault × Nat
  | .ok final => ((final.writes.reverse,final.total),none,final.charged)
  | .error (fault,charged) => (checkpoint,some fault,charged)

theorem frame_eq {groups : List (List (Row Cell))} (cuts : groups.flatten = rows) (state : State Cell) (checkpoint : List (Row Cell) × Int) :
    publish checkpoint (batches kernel shared groups state) = publish checkpoint (serial kernel shared rows state) :=
  congrArg (publish checkpoint) (any_partition kernel shared cuts state)

structure Query (Cell : Type) where
  rows : List (Row Cell)
  ordered : rows.Pairwise (fun left right => left.entity < right.entity)

theorem query_frame_eq (query : Query Cell) (cuts : groups.flatten = query.rows) (total : Int) (fuel : Nat) :
    publish (query.rows,total) (batches kernel shared groups ⟨[],total,fuel,0⟩) =
    publish (query.rows,total) (serial kernel shared query.rows ⟨[],total,fuel,0⟩) :=
  frame_eq kernel shared cuts _ _

end Faux.QueryBatch
