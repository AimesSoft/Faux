import Faux.EditFrame

namespace Faux.B

inductive Mode | value | inoutArg | consume
inductive Prim
  | add | divide | write | read | tryRead | project (step : Step) | edit (action : Action)
  | emit | publicCount | op (name : Nat) | user (index : Nat)
inductive Term
  | lit (value : Val) | var (index : Nat) | fn (which : Prim) | root | yieldTask
  | bind (rhs body : Term) | cond (test yes no : Term) | call (callee : Term) (args : List Term)
  | handle (name : Nat) (body clause : Term)
inductive Arg | data (value : Val) | loc (place : Loc) | fn (which : Prim)
abbrev Env := List Arg
structure Decl where
  modes : List Mode
  body : Term
abbrev Program := List Decl

inductive K
  | bind (body : Term) (env : Env) | branch (yes no : Term) (env : Env)
  | callee (args : List Term) (env : Env)
  | arg (fn : Prim) (mode : Mode) (rest : List (Mode × Term)) (env doneRev : Env) (moves : List Nat)
  | leave (caller : List Nat)
  | handler (name : Nat) (clause : Term) (env : Env)
  | continueWith (inner : List K)
inductive Control | eval (term : Term) (env : Env) | ret (arg : Arg)
  | invoke (fn : Prim) (args : Env) (moves : List Nat)
structure Task where
  control : Control
  stack : List K := []
  owned : List Nat := []
structure Store where
  heap : Exec
  events : List Nat := []
  sleeping : List Task := []
  frame : Nat := 0
inductive Fault | invalidLocation | overlappingInout | zeroDivisor | badCall | spent | unhandled
  deriving DecidableEq, Repr
inductive Job | start (term : Term) | wake (task : Task)
structure Tx where
  checkpoint : Store
  work : Store
  jobs : List Job
structure Segment where
  tx : Tx
  task : Task
  box : List Nat := []
inductive Phase | boundary (store : Store) | schedule (tx : Tx) | running (segment : Segment)
  | faulted (checkpoint : Store) (reason : Fault)
structure Config where
  program : Program
  phase : Phase
  inputs : List (List Term)
inductive Obs | silent | commit (state : Store) | done (events : List Nat) | suspend (events : List Nat)
  | resume | fault (reason : Fault)
inductive StepResult | halt | next (obs : Obs) (config : Config)

def modes (p : Program) : Prim → Option (List Mode)
  | .user i => (p[i]?).map Decl.modes
  | .add | .divide => some [.value, .value]
  | .write => some [.inoutArg, .value]
  | .read | .tryRead | .project _ | .edit _ => some [.inoutArg]
  | .publicCount => some []
  | .emit | .op _ => some [.value]

def conflicts : Env → Bool
  | [] => false
  | .loc place :: rest => rest.any (fun | .loc other => overlap place other | _ => false) || conflicts rest
  | _ :: rest => conflicts rest

def number (value : Val) : Option Nat := match header value [] with
  | some (.basic n) => some n
  | _ => none

abbrev Delta := List Nat
def transfer (delta : Delta) (name : Nat) : Option Delta :=
  if name ∈ delta then some (delta.erase name) else none

inductive MoveArg : Delta → Nat → Delta → Prop where
  | spend (available : name ∈ delta) : MoveArg delta name (delta.erase name)

theorem transfer_sound : transfer before name = some after_ ↔ MoveArg before name after_ := by
  constructor
  · intro success; unfold transfer at success; split at success <;> simp_all
    subst after_; constructor; assumption
  · intro typed; cases typed with | spend live => simp [transfer, live]

theorem no_second_transfer (unique : before.Nodup) (first : MoveArg before name after_) :
    transfer after_ name = none := by
  cases first; simp [transfer, unique.not_mem_erase]

def matchesHandler (name : Nat) : K → Bool
  | .handler allowed _ _ => name == allowed
  | _ => false

inductive Exit
  | more (task : Task) (heap : Exec) (box : List Nat)
  | done | suspend (saved : Task) | fault (reason : Fault)

def finish (s : Segment) : Exit → Obs × Phase
  | .more task heap box => (.silent, .running { s with task, box, tx.work.heap := heap })
  | .fault reason => (.fault reason, .faulted s.tx.checkpoint reason)
  | .done => (.done s.box, .schedule { s.tx with work.events := s.tx.work.events ++ s.box })
  | .suspend saved =>
    let work := { s.tx.work with events := s.tx.work.events ++ s.box, sleeping := s.tx.work.sleeping ++ [saved] }
    (.suspend s.box, .schedule { s.tx with work })

def runSegment (program : Program) (s : Segment) : Exit := Id.run do
    let t := s.task
    let store := s.tx.work
    let heap := store.heap
    let lookup := fun path => getSlot path heap.slots
    let fail := Exit.fault
    let advance := fun ctrl stack => Exit.more { t with control := ctrl, stack } heap s.box
    let ret := fun arg => advance (.ret arg) t.stack
    let unit := Arg.data (basic 0)
    let changed := fun loc action => match heap.checkedApply 0 loc action with
      | none => fail .invalidLocation
      | some h => .more { t with control := .ret unit } h s.box
    match t.control with
    | .eval term env => match term with
      | .lit v => return ret (.data v)
      | .var i => let some a := env[i]? | return fail .badCall
                  return ret a
      | .fn f => return ret (.fn f)
      | .root => let some place := capture lookup 0 [] | return fail .invalidLocation
                 return ret (.loc place)
      | .yieldTask => return .suspend { t with control := .ret unit }
      | .bind a b => return advance (.eval a env) (.bind b env :: t.stack)
      | .cond test yes no => return advance (.eval test env) (.branch yes no env :: t.stack)
      | .call fn args => return advance (.eval fn env) (.callee args env :: t.stack)
      | .handle name body clause => return advance (.eval body env) (.handler name clause env :: t.stack)
    | .ret a => match t.stack with
      | [] => match a with
        | .data _ => return .done
        | _ => return fail .badCall
      | k :: ks => match k with
        | .bind body env => return advance (.eval body (a :: env)) ks
        | .branch yes no env => let .data v := a | return fail .badCall
                                let some n := number v | return fail .badCall
                                return advance (.eval (if n = 0 then no else yes) env) ks
        | .callee args env =>
          let .fn f := a | return fail .badCall
          let some ms := modes program f | return fail .badCall
          if args.length != ms.length then return fail .badCall
          match ms.zip args with
          | [] => return advance (.invoke f [] []) ks
          | (m,x) :: xs => return advance (.eval x env) (.arg f m xs env [] [] :: ks)
        | .arg f m xs env rev moved =>
          let mut operand := a
          let mut owned := t.owned
          let mut sent := moved
          match m, a with
          | .value, .loc place => let some v := heap.resolve 0 place | return fail .invalidLocation
                                  operand := .data v
          | .value, _ | .inoutArg, .loc _ => pure ()
          | .consume, .data v => let some n := number v | return fail .badCall
                                 let some left := transfer owned n | return fail .spent
                                 owned := left
                                 sent := n :: moved
          | _, _ => return fail .badCall
          let rev' := operand :: rev
          let nextTask : Task := match xs with
            | [] => ⟨.invoke f rev'.reverse sent, ks, owned⟩
            | (mode,arg) :: rest => ⟨.eval arg env, .arg f mode rest env rev' sent :: ks, owned⟩
          return .more nextTask heap s.box
        | .leave caller => match a with
          | .loc _ => return fail .badCall
          | _ => return .more ⟨.ret a, ks, caller⟩ heap s.box
        | .handler .. => return advance (.ret a) ks
        | .continueWith inner => return advance (.ret a) (inner ++ ks)
    | .invoke f args moved =>
      if conflicts args then return fail .overlappingInout
      match f, args with
      | .user i, _ => let some d := program[i]? | return fail .badCall
                      return .more ⟨.eval d.body args, .leave t.owned :: t.stack, moved⟩ heap s.box
      | .add, [.data a, .data b] | .divide, [.data a, .data b] =>
        let some x := number a | return fail .badCall
        let some y := number b | return fail .badCall
        match f with
        | .add => return ret (.data (basic (x+y)))
        | _ => if y = 0 then return fail .zeroDivisor else return ret (.data (basic (x/y)))
      | .read, [.loc l] => let some v := heap.resolve 0 l | return fail .invalidLocation
                           return ret (.data v)
      | .tryRead, [.loc l] => return ret (.data ((heap.resolve 0 l).elim (variant "none" (basic 0)) (variant "some")))
      | .project component, [.loc l] =>
        let some place := projectAt lookup heap.value 0 l component | return fail .invalidLocation
        return ret (.loc place)
      | .write, [.loc l, .data v] => return changed l (.assign v)
      | .edit action, [.loc l] => return changed l action
      | .publicCount, [] => return ret (.data (basic store.events.length))
      | .emit, [.data v] => let some n := number v | return fail .badCall
                            return .more { t with control := .ret unit } heap (s.box ++ [n])
      | .op name, [.data v] =>
        let inner := t.stack.takeWhile (!matchesHandler name ·)
        let .handler allowed clause env :: outer := t.stack.dropWhile (!matchesHandler name ·) | return fail .unhandled
        return advance (.eval clause (.data v :: env)) (.continueWith (inner ++ [.handler allowed clause env]) :: outer)
      | _, _ => return fail .badCall

def step (c : Config) : StepResult := Id.run do
  let go := fun obs phase => StepResult.next obs { c with phase }
  match c.phase with
  | .faulted .. => return .halt
  | .boundary store =>
    let input :: _ := c.inputs | return .halt
    let jobs := store.sleeping.map Job.wake ++ input.map Job.start
    return go .silent (.schedule ⟨store, { store with sleeping := [] }, jobs⟩)
  | .schedule tx => match tx.jobs with
    | [] => let committed := { tx.work with frame := tx.checkpoint.frame + 1 }
            return .next (.commit committed) { c with phase := .boundary committed, inputs := c.inputs.drop 1 }
    | job :: rest =>
      let nextTx := { tx with jobs := rest }
      match job with
      | .wake task => return go .resume (.running ⟨nextTx, task, []⟩)
      | .start term => return go .silent (.running ⟨nextTx, ⟨.eval term [], [], []⟩, []⟩)
  | .running s => let (obs, phase) := finish s (runSegment c.program s)
                  return go obs phase

def Terminal (c : Config) : Prop := match c.phase with
  | .faulted .. => True | .boundary _ => c.inputs = [] | _ => False

theorem progress (c : Config) : Terminal c ∨ ∃ obs after_, step c = .next obs after_ := by
  obtain ⟨program,phase,inputs⟩ := c
  cases phase with
  | faulted => exact Or.inl trivial
  | boundary store => cases inputs <;> first | exact Or.inl rfl | exact Or.inr ⟨_, _, rfl⟩
  | running seg => exact Or.inr ⟨_, _, rfl⟩
  | schedule tx => obtain ⟨saved,work,jobs⟩ := tx; cases jobs with
                   | nil => exact Or.inr ⟨_, _, rfl⟩
                   | cons job rest => cases job <;> exact Or.inr ⟨_, _, rfl⟩

inductive Trace : Nat → Config → List Obs → Config → Prop where
  | zero : Trace 0 c [] c
  | cons : step c = .next obs mid → Trace n mid tail last → Trace (n+1) c (obs :: tail) last

theorem trace_unique (left : Trace n c xs last) (right : Trace n c ys other) : xs = ys ∧ last = other := by
  induction left generalizing ys other with
  | zero => cases right; exact ⟨rfl, rfl⟩
  | cons one _ ih => cases right with
    | cons two tail => rw [one] at two; cases two; obtain ⟨rfl,rfl⟩ := ih tail; exact ⟨rfl,rfl⟩

def visible : Obs → Bool | .silent => false | _ => true

theorem observable_prefix (short : Trace n c xs last) (long : Trace m c ys other) (le : n ≤ m) :
    xs.filter visible <+: ys.filter visible := by
  induction short generalizing m ys other with
  | zero => simp
  | cons one tail ih =>
    cases long with
    | zero => omega
    | cons two rest =>
      rw [one] at two; cases two
      obtain ⟨suffix,eq⟩ := ih rest (by omega)
      exact ⟨suffix, by simp [List.filter_cons]; split <;> simp [eq]⟩

theorem fresh_segment (p : Program) (inputs : List (List Term)) (check work : Store) (task : Task) (jobs : List Job) :
    step ⟨p, .schedule ⟨check, work, .wake task :: jobs⟩, inputs⟩ =
      .next .resume ⟨p, .running ⟨⟨check, work, jobs⟩, task, []⟩, inputs⟩ := rfl

theorem fault_stops (program : Program) (checkpoint : Store) (reason : Fault) (inputs : List (List Term)) :
    step ⟨program, .faulted checkpoint reason, inputs⟩ = .halt := rfl

theorem rollback_exact (hit : step ⟨program, .running segment, inputs⟩ = .next (.fault reason) after_) :
    after_ = ⟨program, .faulted segment.tx.checkpoint reason, inputs⟩ := by
  cases h : runSegment program segment <;> simp_all [step, finish] <;> grind

-- D2: progress here; config_preservation and trace_sound in Preservation (with Inv).
-- D3: inv_trace and distinct_resume_ordinals cover ownership and suspension occurrences.
-- Open beyond this kernel: repeated lexical next cannot forward a consumed caller argument twice.
-- D5/D6: from_initial, machine_read_safety and machine_edit_safety (Provenance/Ownership).

end Faux.B
