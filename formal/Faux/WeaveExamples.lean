import Faux.WeaveTyping
import Faux.MachineExamples

namespace Faux.B.W.Examples
set_option maxRecDepth 16384
set_option maxHeartbeats 1000000
open Faux.B.Tests (num committed inspectRun start)

def run (src : Source) (ps : List Patch) (terms : List Term) (fuel := 600) := do
  let program ← (weave src ps).toOption
  committed (inspectRun fuel (start (basic 0) [terms] program)).2

def patch (site rank : Nat) (b : Body) : Patch := {target := site, priority := rank, around := b,self := b.own}
def twice : Body := .bind .next .next
def event (n : Nat) := app .emit [num n]
def entry := app (.user 0) []
def counter : Term := app .write [.var 0,app .add [app .read [.var 0],num 1]]
def layers : Source := [⟨[],indirectCallSites 1 2 (.bind (event 10) (.fn (.user 1)))
    [.place (.bind (event 11) .root),.data (.bind (event 12) (num 4))]⟩,
  ⟨[.inoutArg,.value],.raw (.bind counter (app .emit [app .read [.var 1]]))⟩]

theorem layer_runs : run layers [patch 1 0 (replace 0)] [entry] = some (basic 0,[],1) ∧
    run layers [patch 1 0 twice] [entry] = some (basic 2,[10,11,12,1,10,11,12,2],1) ∧
    run layers [patch 2 0 (replace 0)] [entry] = some (basic 0,[10,11,12],1) ∧
    run layers [patch 2 0 twice] [entry] = some (basic 2,[10,11,12,1,2],1) := by exact ⟨rfl,rfl,rfl,rfl⟩

def single : Source := [⟨[],.node 1 (.raw (num 0))⟩]
theorem ordering : run single [patch 1 1 (before 7),patch 1 2 (before 8)] [entry] = some (basic 0,[7,8],1) ∧
    run single [patch 1 2 (before 7),patch 1 1 (before 8)] [entry] = some (basic 0,[8,7],1) ∧
    run layers [patch 1 2 (replace 0),patch 2 1 (before 7)] [entry] = some (basic 0,[],1) := by exact ⟨rfl,rfl,rfl⟩

def recursive : Source := [⟨[.value],.node 1 (.raw (.cond (.var 0) (.call (.fn (.user 0)) [num 0]) (event 9)))⟩]
theorem reentry : run recursive [patch 1 0 (before 7),patch 1 1 (after 8)] [app (.user 0) [num 1]] =
    some (basic 0,[7,7,9,8,8],1) := by rfl

def bump : Body := .store 0 (.plus (.load 0) (.num 1))
def capturePatch (body : Body) : Patch := {patch 1 0 body with reads := [0], writes := [0]}
def captureSrc : Source := [⟨[],.bind (.raw .root) (.bind (.node 1 (.raw (app .read [.var 0])) ⟨[0],[0]⟩)
    (.raw (app .emit [app .add [.var 0,app .read [.var 1]]])))⟩]
theorem captured : run captureSrc [capturePatch (.bind (.num 55) (.bind bump .next))] [entry] = some (basic 1,[2],1) := by decide +kernel

def testDecl : Source := [⟨[.inoutArg],.node 1 (.raw (num 0)) ⟨[0],[0]⟩⟩]
def members := [1,2,3,4].map fun n => Term.cond (app (.user 0) [.root]) (event n) (num 0)
theorem eliminated_loop : run testDecl [] members = some (basic 0,[],1) ∧
    run testDecl [capturePatch (.bind bump (.num 1))] members = some (basic 4,[1,2,3,4],1) := by decide +kernel

def testAPI (row : Row) : Interface := ⟨.basic,[⟨[.place .basic],.basic,row⟩],fun _ => none,[]⟩
def counting := capturePatch (.bind bump (.num 1))
theorem open_effects : ProgramWT (testAPI []) (splice testDecl []) ∧
    ∃ program, weave testDecl [counting] = .ok program ∧ ProgramWT (testAPI [.read,.write]) program := by
  constructor
  · exact .cons ⟨rfl,[],.lit (.basic 0)⟩ .nil
  · refine ⟨_,rfl,weave_preserves (policy := fun _ => false) (ps := [counting]) (s := testDecl) ?_ rfl⟩
    apply Aligned.cons _ Aligned.nil
    refine ⟨rfl,Eq,[], .node (.raw (flow := Eq) (fun x y eq => eq ▸ .lit (.basic 0))) ?_,rfl⟩
    apply ChainWT.cons _ ChainWT.nil
    constructor
    refine ⟨by simp [counting,capturePatch,patch,bump,Body.own],?_⟩
    rintro x y rfl
    exact .bind (.store rfl (by decide) (.plus (.load rfl (by decide)) .num)) .num

theorem rejects_permissions : (bindSite testDecl {counting with reads := []}).toOption.isNone ∧
    (bindSite testDecl {counting with self := [.write]}).toOption.isNone ∧
    (bindSite testDecl counting (· == .write)).toOption.isNone := by decide

def timed (t : Term) (frames : List (List Term)) := do
  let program ← (weave [⟨[],.node 1 (.raw t)⟩] [patch 1 0 (after 8)]).toOption
  return (inspectRun 150 (start (basic 0) frames program)).2
theorem after_exits : (timed .yieldTask [[entry]] >>= committed) = some (basic 0,[],1) ∧
    (timed .yieldTask [[entry],[]] >>= committed) = some (basic 0,[8],2) ∧
    (timed Tests.boom [[entry]] >>= Tests.stopped) = some (.zeroDivisor,[],0) := by decide +kernel

def sequenceSource : Source := [⟨[],.node 1 (.raw (.lit (sequence [basic 3])))⟩]
def sequenceAPI : Interface := ⟨.sequence .basic,[⟨[],.sequence .basic,[.emit]⟩],fun _ => none,[]⟩

theorem sequence_after : ∃ program, weave sequenceSource [patch 1 0 (after 8)] = .ok program ∧
    ProgramWT sequenceAPI program ∧ committed (inspectRun 120 (start (sequence []) [[app .write [.root,entry]]] program)).2 =
      some (sequence [basic 3],[8],1) := by
  refine ⟨_,rfl,weave_preserves (policy := fun _ => false) (s := sequenceSource) (ps := [patch 1 0 (after 8)]) ?_ rfl,by decide +kernel⟩
  refine .cons ⟨rfl,Eq,[],.dataNode (.raw (flow := Eq) ?_) (.cons ?_ ?_ .nil),rfl⟩ .nil
  · intro _ _ eq; subst_vars; exact .lit (.sequence (by simp; exact .basic 3))
  · decide
  · intro _ _ pass; exact after_data (by decide) pass

end Faux.B.W.Examples
