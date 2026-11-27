import Faux.Preservation

namespace Faux.B.W

structure YieldFacts where
  site : Option (List Nat) := none
  calls : List Nat := []

def YieldFacts.join (left right : YieldFacts) : YieldFacts :=
  ⟨left.site.orElse (fun _ => right.site), left.calls ++ right.calls⟩
def YieldFacts.child (index : Nat) (facts : YieldFacts) : YieldFacts :=
  { facts with site := facts.site.map (index :: ·) }

mutual
def yieldFacts (functions handlers : List Nat) : Term → YieldFacts
  | .yieldTask => ⟨some [],[]⟩
  | .lit _ | .var _ | .root | .fn _ => {}
  | .bind rhs body => ((yieldFacts functions handlers rhs).child 0).join ((yieldFacts functions handlers body).child 1)
  | .handle _ body clause => ((yieldFacts functions handlers body).child 0).join ((yieldFacts functions handlers clause).child 1)
  | .cond test yes no => ((yieldFacts functions handlers test).child 0).join
      (((yieldFacts functions handlers yes).child 1).join ((yieldFacts functions handlers no).child 2))
  | .call target args =>
    let edges := match target with
      | .fn (.user id) => [id] | .fn (.op _) => handlers | .fn _ => [] | _ => functions ++ handlers
    ((yieldFacts functions handlers target).child 0).join ((yieldArgFacts functions handlers 1 args).join ⟨none,edges⟩)
def yieldArgFacts (functions handlers : List Nat) (index : Nat) : List Term → YieldFacts
  | [] => {}
  | term :: rest => ((yieldFacts functions handlers term).child index).join (yieldArgFacts functions handlers (index+1) rest)
end

abbrev YieldGraph := List YieldFacts
def yieldGraph (program : Program) (roots : List Term) : YieldGraph :=
  let bodies := program.map Decl.body ++ roots
  bodies.map (yieldFacts (List.range program.length) (List.range bodies.length))

inductive YieldRoute (graph : YieldGraph) : Nat → List Nat → List Nat → Prop where
  | site : graph[node]? = some facts → facts.site = some addr → YieldRoute graph node [node] addr
  | caller : graph[node]? = some facts → callee ∈ facts.calls → YieldRoute graph callee path addr →
      YieldRoute graph node (node :: path) addr

def MayYield (graph : YieldGraph) (node : Nat) := ∃ path addr, YieldRoute graph node path addr

structure YieldMark where
  route : List Nat
  address : List Nat
  deriving DecidableEq, Repr

abbrev Marks := Nat → Option YieldMark
def candidate (graph : YieldGraph) (marks : Marks) (node : Nat) : Option YieldMark := do
  let facts ← graph[node]?
  if let some addr := facts.site then return ⟨[node],addr⟩
  let callee ← facts.calls.find? (fun target => (marks target).isSome)
  let downstream ← marks callee
  return ⟨node :: downstream.route,downstream.address⟩

def closeMarks (graph : YieldGraph) (todo : List Nat) (marks : Marks) : Marks :=
  match _hit : todo.find? (fun node => (candidate graph marks node).isSome) with
  | none => marks
  | some node => closeMarks graph (todo.erase node) (fun other => if other = node then candidate graph marks node else marks other)
termination_by todo.length
decreasing_by have mem := List.mem_of_find?_eq_some _hit; have := List.length_pos_of_mem mem; simp [List.length_erase_of_mem mem]; omega

def marking (graph : YieldGraph) := closeMarks graph (List.range graph.length) (fun _ => none)

theorem candidate_sound (safe : ∀ n m, marks n = some m → YieldRoute graph n m.route m.address)
    (hit : candidate graph marks node = some mark) : YieldRoute graph node mark.route mark.address := by
  unfold candidate at hit
  cases found : graph[node]? <;> simp [found] at hit
  rename_i facts; cases site : facts.site <;> simp [site] at hit
  · cases edge : facts.calls.find? (fun target => (marks target).isSome) <;> simp [edge] at hit
    rename_i target; cases dest : marks target <;> simp [dest] at hit
    subst mark; exact .caller found (List.mem_of_find?_eq_some edge) (safe _ _ dest)
  · subst mark; exact .site found site

theorem close_marks_sound (safe : ∀ n m, marks n = some m → YieldRoute graph n m.route m.address) :
    ∀ n m, closeMarks graph todo marks n = some m → YieldRoute graph n m.route m.address := by
  intro n m; rw [closeMarks]; cases hit : todo.find? _
  · exact safe _ _
  · apply close_marks_sound; intro k val hit; split at hit
    · rename_i eq; subst k; exact candidate_sound safe hit
    · exact safe _ _ hit
termination_by todo.length
decreasing_by have mem := List.mem_of_find?_eq_some hit; have := List.length_pos_of_mem mem; simp [List.length_erase_of_mem mem]; omega

theorem candidate_caller (found : graph[node]? = some facts) (edge : target ∈ facts.calls)
    (marked : (marks target).isSome) : (candidate graph marks node).isSome := by
  unfold candidate; simp [found]; cases facts.site <;> simp
  cases hit : facts.calls.find? (fun n => (marks n).isSome) with
  | none => exact False.elim (List.find?_eq_none.mp hit target edge marked)
  | some n => have ok := List.find?_some hit; cases eq : marks n <;> simp_all

theorem close_marks_complete {graph : YieldGraph} {todo : List Nat} {marks : Marks}
    (cover : ∀ n, n < graph.length → n ∉ todo → (marks n).isSome) :
    ∀ n, MayYield graph n → (closeMarks graph todo marks n).isSome := by
  intro n possible; rw [closeMarks]; cases hit : todo.find? (fun k => (candidate graph marks k).isSome) with
  | none =>
    obtain ⟨path,addr,route⟩ := possible
    induction route with
    | @site node facts addr found site =>
      by_cases inTodo : node ∈ todo
      · exact False.elim (List.find?_eq_none.mp hit _ inTodo (by simp [candidate,found,site]))
      · exact cover _ (List.getElem?_eq_some_iff.mp found).choose inTodo
    | @caller node facts callee path addr found edge _ ih =>
      by_cases inTodo : node ∈ todo
      · exact False.elim (List.find?_eq_none.mp hit _ inTodo (candidate_caller found edge ih))
      · exact cover _ (List.getElem?_eq_some_iff.mp found).choose inTodo
  | some node =>
    apply close_marks_complete _ _ possible
    intro k bound absent; split
    · rename_i eq; subst k; have valid := List.find?_some hit; exact valid
    · apply cover _ bound; intro mem; exact absent ((List.mem_erase_of_ne (by assumption)).2 mem)
termination_by todo.length
decreasing_by have mem := List.mem_of_find?_eq_some hit; have := List.length_pos_of_mem mem; simp [List.length_erase_of_mem mem]; omega

theorem marking_exact (graph : YieldGraph) (node : Nat) : (marking graph node).isSome ↔ MayYield graph node := by
  constructor
  · intro marked; cases hit : marking graph node with
    | none => simp [hit] at marked
    | some m => exact ⟨_,_,close_marks_sound (marks := fun _ => none) (by simp) _ _ hit⟩
  · apply close_marks_complete; simp

def checkSync (graph : YieldGraph) (sync : List Nat) : Except YieldMark Marks :=
  let marks := marking graph
  match sync.findSome? marks with
  | some path => .error ⟨path.route.reverse,path.address⟩
  | none => .ok marks

theorem sync_diagnostic (boundary : node ∈ sync) (reachable : MayYield graph node) :
    ∃ diag origin, checkSync graph sync = .error diag ∧ origin ∈ sync ∧ YieldRoute graph origin diag.route.reverse diag.address := by
  unfold checkSync; dsimp only
  cases hit : sync.findSome? (marking graph) with
  | none => have := List.findSome?_eq_none_iff.mp hit _ boundary
            have := (marking_exact graph node).2 reachable; simp_all
  | some path => obtain ⟨origin,mem,found⟩ := List.exists_of_findSome?_eq_some hit
                 exact ⟨⟨path.route.reverse,path.address⟩,origin,rfl,mem,by simpa using close_marks_sound (marks := fun _ => none) (by simp) _ _ found⟩

inductive CallsTo (graph : YieldGraph) : Nat → Nat → Prop where
  | refl : CallsTo graph index index
  | step : graph[caller]? = some facts → callee ∈ facts.calls → CallsTo graph callee target → CallsTo graph caller target

theorem caller_marked (path : CallsTo graph caller callee) (possible : MayYield graph callee) :
    (marking graph caller).isSome := by
  apply (marking_exact ..).2
  induction path with
  | refl => exact possible
  | step found edge _ ih => obtain ⟨_,_,tail⟩ := ih possible; exact ⟨_,_,.caller found edge tail⟩

inductive ClosureIssue | weaving (error : Diag) | missingBoundary (index : Nat) | syncYield (path : YieldMark)

def weaveChecked (source : Source) (patches : List Patch) (roots : List Term) (sync : List Nat) :
    Except ClosureIssue (Program × Marks) := do
  let program ← (weave source patches).mapError .weaving
  let graph := yieldGraph program roots
  if let some index := sync.find? (fun i => decide (i ≥ graph.length)) then throw (.missingBoundary index)
  let marks ← (checkSync graph sync).mapError .syncYield
  return (program,marks)

theorem injected_path : let source : Source := [⟨[],.raw (app (.user 1) [])⟩,⟨[],.node 7 (.raw (.lit (basic 0)))⟩]
    let patch : Patch := {target := 7, priority := 0, self := [.suspend], around := .bind .yieldTask .next}
    weaveChecked source [patch] [app (.user 0) []] [2] = .error (.syncYield ⟨[1,0,2],[0]⟩) := by cbv

theorem accepted_sync (ok : checkSync graph sync = .ok marks) (boundary : node ∈ sync) : ¬ MayYield graph node := by
  intro possible; obtain ⟨_,_,err,_⟩ := sync_diagnostic boundary possible; rw [ok] at err; contradiction

theorem stack_suspend (frames : StackWT api stack src dest) (effect : Effect.suspend ∈ src.row) :
    Effect.suspend ∈ dest.row := by
  cases frames with
  | nil => exact effect
  | cons head tail => apply stack_suspend tail; cases head <;> simp_all
termination_by stack.length

theorem yield_at_task_root (typed : ConfigWT api ⟨program,.running seg,inputs⟩) (hit : seg.task.control = .eval .yieldTask env) :
    ∃ port result row post, ControlWT api seg.task.owned seg.task.control port ∧
      StackWT api seg.task.stack port ⟨.data result,row,post⟩ ∧ ClosedRow row ∧ Effect.suspend ∈ row := by
  obtain ⟨port,result,row,post,ctrl,frames,closed⟩ := typed.2.2.2
  refine ⟨_,_,_,_,ctrl,frames,closed,stack_suspend frames ?_⟩
  rw [hit] at ctrl; cases ctrl with | eval _ checked => cases checked; assumption

-- Open W-5: in a checked image yield cannot execute inside a synchronous external
-- call. K.leave stores Delta, not boundary identity; relate dynamic extents to
-- graph nodes, including extents captured in continueWith and resumed later.

end Faux.B.W
