import Faux

open Faux

private def faultSite (key : String) : QueryBatch.Site := ⟨"test::loop",key,["test::layer"],1⟩

private def kernel : QueryBatch.Kernel Unit Int :=
  ⟨fun _ row => if row.entity = 4 then .error ("divide-zero",faultSite "div") else .ok (row.cells+1,row.cells),
   faultSite "charge",faultSite "sum",-8,7⟩

private def faultAt (groups : List (List (QueryBatch.Row Int))) (fuel : Nat) : Option (QueryBatch.Fault × Nat) :=
  match QueryBatch.batches kernel () groups ⟨[],0,fuel,0⟩ with
  | .error fault => some fault | .ok _ => none

example : faultAt [[⟨1,6⟩],[],[⟨2,2⟩,⟨3,-2⟩,⟨4,0⟩]] 4 = some (⟨"overflow",faultSite "sum",2,1⟩,2) := by decide
example : faultAt [[⟨1,6⟩],[⟨2,2⟩,⟨4,0⟩]] 1 = some (⟨"fuel-exhausted",faultSite "charge",2,1⟩,1) := by decide
example : faultAt [[⟨1,6⟩],[⟨3,-2⟩,⟨4,0⟩]] 5 = some (⟨"divide-zero",faultSite "div",4,2⟩,3) := by decide

#guard FixWords.add ⟨0x7fffffff,0xffffffff⟩ ⟨0,1⟩ = none
#guard FixWords.mul ⟨0xffffffff,0xffffffff⟩ ⟨0,1⟩ = some ⟨0xffffffff,0xffffffff⟩

open Faux.Core Faux.Core.RowEffects

private def node (key : String) (op : Op) (kids : List String := []) : Node :=
  {key,op,ty := .prim "i32",edges := kids.map (⟨·,.read⟩),site := default}

private def demo (term : QueryTerm) (target : String) (op : Op) (patch : Bool) : Bool := Id.run do
  let id : Core.Id := ⟨"test","C"⟩
  let owner : Core.Id := ⟨"test","loop"⟩
  let slot : Slot := ⟨"current",.named id,if term == .write then .inout else .ref,none⟩
  let start := node "open" (.openCursor (.rows [(id,term)] false))
  let nodes := [start,node "root" (.bind ⟨"cursor",.prim "cursor",.val,none⟩) ["open","loop"],
    node "loop" .loop ["advance"],node "advance" (.advanceRow (.tuple [.any,.bind "current"]) [slot]) ["handle","body","stop"],
    node "handle" (.local "cursor"),node "stop" (.brk 0),node "body" .block ["store"],node "store" op ["field","one"],
    node "field" (.field "count") ["place"],node "place" (.localPos target),node "one" (.lit 1)]
  let layer : Core.Patch := ⟨owner,⟨owner,"one"⟩,{},.before,none,[]⟩
  let prog : Loaded := {host := "test",mods := [],ds := [],domains := [],regions := if patch then [(layer.target,⟨none,[layer]⟩)] else []}
  return (checkLoop prog owner ⟨nodes,"root"⟩ start).isOk

#guard demo .write "current" .store false
#guard !demo .read "current" .store false
#guard !demo .write "other" .store false
#guard !demo .write "current" .destroy false
#guard !demo .write "current" .store true
