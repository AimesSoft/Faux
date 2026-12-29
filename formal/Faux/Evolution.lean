import Std

/-!
03 §四的零参计数器子集。只处理解析完的全限定函数和 replace 子句。
整数正文是字面量或一次词法调用，子句的目标必须是普通函数。
作用域只有声明自身的模块，没有局部变量、隐式捕获、重载或 next。
-/
namespace Faux.Evolution

abbrev Key := Nat × Nat

inductive Body where
  | literal (n : Int)
  | call (key : Key)
  deriving DecidableEq

structure Item where
  key : Key
  source : Nat
  target : Option Key
  body : Body
  deriving DecidableEq

abbrev Graph := List Item

def declared (g : Graph) (key : Key) : Bool :=
  g.any fun d => decide (d.key = key ∧ d.target = none)

def inScope (g : Graph) (d : Item) : Bool :=
  let targetOK := match d.target with
    | none => true
    | some t => declared g t
  let bodyOK := match d.body with
    | .literal n => decide (-2147483648 ≤ n ∧ n ≤ 2147483647)
    | .call k => decide (k.1 = d.key.1) && declared g k
  targetOK && bodyOK

structure Edit where
  base : Graph
  added : Graph

/-- 版本身份包括定义的来源。一个目标至多有一个替换子句。 -/
def derive (p : Graph) (e : Edit) : Option Graph :=
  if p = e.base ∧ e.added ≠ [] ∧
      ((p ++ e.added).map Item.key).Nodup ∧
      ((p ++ e.added).filterMap Item.target).Nodup ∧
      (p ++ e.added).all (inScope (p ++ e.added)) = true then
    some (p ++ e.added)
  else none

theorem derive_closed {p q : Graph} {e : Edit} (ok : derive p e = some q) :
    p = e.base ∧ q = p ++ e.added ∧ (q.map Item.key).Nodup ∧
    (q.filterMap Item.target).Nodup ∧ ∀ d ∈ q, inScope q d = true := by
  unfold derive at ok
  split at ok
  · rename_i checks
    cases ok
    exact ⟨checks.1, rfl, checks.2.2.1, checks.2.2.2.1, List.all_eq_true.mp checks.2.2.2.2⟩
  · cases ok

theorem added_scoped {p q : Graph} {e : Edit} (ok : derive p e = some q)
    {d : Item} (added : d ∈ e.added) : inScope q d = true := by
  obtain ⟨_, shape, _, _, allItems⟩ := derive_closed ok
  apply allItems
  rw [shape]
  exact List.mem_append.mpr (Or.inr added)

/-- 调用只在工作的图内分派。越过求值深度或找不到定义时故障。 -/
def resolve (g : Graph) (k : Key) : Option Item :=
  match g.find? (fun d => decide (d.target = some k)) with
  | some d => some d
  | none => g.find? (fun d => decide (d.key = k ∧ d.target = none))

def eval (g : Graph) : Nat → Key → Option Int
  | 0, _ => none
  | fuel + 1, k => do
    let d ← resolve g k
    match d.body with
    | .literal n => some n
    | .call next => eval g fuel next

structure Work where
  program : Graph
  generation : Nat
  deriving DecidableEq

structure State where
  owner : Nat
  program : Graph
  generation : Nat
  value : Int
  active : Option Work
  deriving DecidableEq

def enter (s : State) : State :=
  match s.active with
  | some _ => s
  | none => { s with active := some ⟨s.program, s.generation⟩ }

theorem enter_freezes (s : State) (idle : s.active = none) :
    (enter s).active = some ⟨s.program, s.generation⟩ := by
  simp [enter, idle]

def amount : Key := (0, 0)

/-- 延迟的工作使用自己的图，并在真正执行时读取最新的计数。 -/
def pending (s : State) : Option Int := do
  let w ← s.active
  let stride ← eval w.program w.program.length amount
  let n := s.value + stride
  if -2147483648 ≤ n ∧ n ≤ 2147483647 then some n else none

def finish (s : State) (fault : Bool) : State :=
  { s with active := none,
           value := if fault then s.value else (pending s).getD s.value }

theorem write_fault (s : State) : finish s true = { s with active := none } := by
  simp [finish]

theorem no_result (s : State) (failed : pending s = none) :
    finish s false = { s with active := none } := by
  simp [finish, failed]

structure Plan where
  owner : Nat
  generation : Nat
  candidate : Graph
  migrationFails : Bool

def prepare (s : State) (e : Edit) (migrationFails : Bool) : Option Plan :=
  (derive s.program e).map fun q => ⟨s.owner, s.generation, q, migrationFails⟩

theorem prepared_origin {s : State} {e : Edit} {failed : Bool} {p : Plan}
    (ok : prepare s e failed = some p) :
    p.owner = s.owner ∧ p.generation = s.generation ∧ derive s.program e = some p.candidate := by
  unfold prepare at ok
  cases h : derive s.program e with
  | none => simp [h] at ok
  | some q =>
    simp [h] at ok
    subst p
    exact ⟨rfl, rfl, rfl⟩

inductive Verdict where
  | invalid | stale | blocked | failed | adopted
  deriving DecidableEq

def verdict (s : State) (p : Plan) : Verdict :=
  if p.owner ≠ s.owner then .invalid
  else if p.generation ≠ s.generation then .stale
  else if s.active.isSome then .blocked
  else if p.migrationFails then .failed
  else .adopted

def adopt (s : State) (p : Plan) : State :=
  if verdict s p = .adopted then
    { s with program := p.candidate, generation := s.generation + 1 }
  else s

theorem rejected_unchanged {s : State} {p : Plan} (reject : verdict s p ≠ .adopted) :
    adopt s p = s := by
  simp [adopt, reject]

theorem failed_migration {s : State} {p : Plan}
    (owner : p.owner = s.owner) (current : p.generation = s.generation)
    (idle : s.active = none) (fault : p.migrationFails = true) :
    verdict s p = .failed ∧ adopt s p = s := by
  have failed : verdict s p = .failed := by simp [verdict, owner, current, idle, fault]
  exact ⟨failed, rejected_unchanged (by simp [failed])⟩

theorem fixed_during_work {s : State} {w : Work} (busy : s.active = some w) (p : Plan) :
    adopt s p = s := by
  apply rejected_unchanged
  unfold verdict
  split
  · intro h; cases h
  · split
    · intro h; cases h
    · simp [busy]

theorem keeps_latest_value (s : State) (p : Plan) : (adopt s p).value = s.value := by
  unfold adopt
  split <;> rfl

theorem stale_cannot_publish {s : State} {p : Plan} (owner : p.owner = s.owner)
    (older : p.generation < s.generation) : verdict s p = .stale ∧ adopt s p = s := by
  have stale : verdict s p = .stale := by simp [verdict, owner, Nat.ne_of_lt older]
  exact ⟨stale, rejected_unchanged (by simp [stale])⟩

theorem old_plan_after_adoption {s : State} {p q : Plan} (owner : q.owner = s.owner)
    (same : q.generation = s.generation) (accepted : verdict s p = .adopted) :
    verdict (adopt s p) q = .stale ∧ adopt (adopt s p) q = adopt s p := by
  apply stale_cannot_publish
  · simp [adopt, accepted, owner]
  · simp [adopt, accepted, same]

namespace Counter

def stride : Key := (1, 0)
def initial : Graph := [⟨amount, 0, none, .literal 1⟩]
def extra (n : Int) : Graph :=
  [⟨stride, 1, none, .literal n⟩, ⟨(1, 1), 1, some amount, .call stride⟩]
def amend (n : Int) : Graph := [⟨(2, 0), 2, some stride, .literal n⟩]
def tick (s : State) := finish (enter s) false

def trace : Option (List (Nat × Int)) := do
  let s := tick ⟨0, initial, 0, 0, none⟩
  let a ← prepare s ⟨initial, extra 2⟩ false
  let t := tick (adopt s a)
  let b ← prepare t ⟨initial ++ extra 2, amend 5⟩ false
  let u := tick (adopt t b)
  let v := tick (adopt u b)
  return [s, t, u, v].map fun st => (st.generation, st.value)

example : trace = some [(0, 1), (1, 3), (2, 8), (2, 13)] := by decide
example : derive (initial ++ extra 4) ⟨initial ++ extra 2, amend 5⟩ = none := by decide
example : derive initial ⟨initial, [⟨(1, 1), 1, some amount, .call stride⟩]⟩ = none := by decide

end Counter
end Faux.Evolution
