import Faux.Preservation
import Faux.WeaveExamples

namespace Faux.B.W

def atInvoke (program : Program) (tx : Tx) (inputs : List (List Term)) (box : List Nat)
    (index : Nat) (args : Env) (moved caller : Delta) (stack : List K) : Config :=
  ⟨program, .running ⟨tx, ⟨.invoke (.user index) args moved, stack, caller⟩, box⟩, inputs⟩

theorem layer_entry_step (declAt : program[index]? = some decl) :
    step (atInvoke program tx inputs box index args moved caller stack) =
      if conflicts args then .next (.fault .overlappingInout)
        ⟨program, .faulted tx.checkpoint .overlappingInout, inputs⟩
      else .next .silent ⟨program, .running ⟨tx,
        ⟨.eval decl.body args, .leave caller :: stack, moved⟩, box⟩, inputs⟩ := by
  cases clash : conflicts args <;> simp [atInvoke, step, runSegment, finish, clash, declAt]

theorem layer_move_step (readName : number value = some key) (sent : transfer owned key = some left) :
    step ⟨program,.running ⟨tx,⟨.ret (.data value),
      .arg (.user index) .consume [] env previous moved :: stack,owned⟩,box⟩,inputs⟩ =
    .next .silent (atInvoke program tx inputs box index (.data value :: previous).reverse
      (key :: moved) left stack) := by
  simp [atInvoke, step, runSegment, finish, readName, sent]

theorem woven_callSites_sound {base : Source} {target : Fin base.length}
    (closed : Aligned (ClosedDecl api (ordered patches))
      (callSites base target callerModes outer args layers) api.functions)
    (woven : weave (callSites base target callerModes outer args layers) patches = .ok program)
    (typed : HasType val api.root) (roots : ∀ frame ∈ inputs, ∀ term ∈ frame, RootWT api term)
    (path : Trace n ⟨program,.boundary ⟨.init val,[],[],0⟩,inputs⟩ events last) :
    (ConfigWT api last ∧ Inv last) ∧ ∀ reason, .fault reason ∈ events → SpecFault reason :=
  woven_sound closed woven typed roots path

namespace Examples
open Tests (num inspectRun stopped committed)

private def mixedSig : Signature := ⟨[.place .basic,.place .basic,.consume 5],.basic,[]⟩
private def mixedAPI : Interface := ⟨.basic,[mixedSig,mixedSig,mixedSig],fun _ => none,[]⟩
private def mixedBase : Source := [⟨mixedSig.params.map Param.mode,.raw (num 0)⟩]
private def mixedSource := callSites mixedBase ⟨0,by decide⟩ (mixedSig.params.map Param.mode) 1
  [.var 0,.var 1,.var 2] [⟨2,some [.var 1,.var 0,.var 2],{}⟩]
private def spendFive : Flow := fun pre post => pre = [5] ∧ post = []

theorem mixed_closed : Aligned (ClosedDecl mixedAPI (ordered [patch 2 0 .next])) mixedSource mixedAPI.functions := by
  refine .cons ⟨rfl,Eq,[5],.raw (fun _ _ eq => eq ▸ .lit (.basic _)),rfl⟩ (.cons ?_ (.cons ?_ .nil))
  · refine ⟨rfl,spendFive,[],.node (.raw ?_) .nil, rfl, rfl⟩
    rintro _ _ ⟨rfl,rfl⟩
    exact .call (.fn (.user (index := 2) (sig := mixedSig) rfl))
      (.cons (.var rfl) .forward (.cons (.var rfl) .forward
        (.cons (.var rfl) (.move (.spend (by decide))) .nil rfl) rfl) rfl) (by simp [mixedSig])
  · refine ⟨rfl,spendFive,[],.node (.raw (flow := spendFive) ?_) (.cons ?_ .nil), rfl, rfl⟩
    · rintro _ _ ⟨rfl,rfl⟩
      exact .call (.fn (.user (index := 0) (sig := mixedSig) rfl))
        (.cons (.var rfl) .forward (.cons (.var rfl) .forward
          (.cons (.var rfl) (.move (.spend (by decide))) .nil rfl) rfl) rfl) (by simp [mixedSig])
    · exact ⟨fun _ mem => mem, fun _ _ pass => .next pass⟩

private def locations := [app (.project (.idx 0)) [.root], app (.project (.idx 1)) [.root]]
private def probe (args : List Term) (changed : Option (List Term)) (outerBody := before 7) := do
  let base : Source := [⟨[.inoutArg,.inoutArg], .raw Tests.boom⟩]
  let src := callSites base ⟨0,by decide⟩ [] 1 args [⟨2,changed,{}⟩,⟨3,none,{}⟩]
  let program ← (weave src [patch 2 0 outerBody, patch 3 1 (replace 0)]).toOption
  return (inspectRun 200 (Tests.start (sequence [basic 0,basic 1]) [[app (.user 1) []]] program)).2

theorem original_and_next_checks :
    (probe [.root,.root] none (replace 0) >>= stopped) = some (.overlappingInout,[],0) ∧
    (probe locations (some [.var 1,.var 1]) >>= stopped) = some (.overlappingInout,[],0) ∧
    (probe locations (some [.var 1,.var 0]) >>= committed) = some (sequence [basic 0,basic 1],[7],1) := by
  exact ⟨rfl,rfl,rfl⟩

private def ownProbe (around : Body) := do
  let base : Source := [⟨[.consume], .raw (event 8)⟩]
  let src := callSites base ⟨0,by decide⟩ [.consume] 1 [.var 0] [⟨2,none,{}⟩]
  let program ← (weave src [patch 2 0 around]).toOption
  let owner : Task := ⟨.eval (app (.user 1) [num 5]) [], [], [5]⟩
  return (inspectRun 150 ⟨program,.boundary ⟨.init (basic 0),[],[owner],0⟩,[[]]⟩).2

theorem own_layer_runs :
    (ownProbe (before 7) >>= committed) = some (basic 0,[7,8],1) ∧
    (ownProbe twice >>= stopped) = some (.spent,[],0) := ⟨rfl,rfl⟩

end Examples
end Faux.B.W
