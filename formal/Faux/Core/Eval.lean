import Faux.Core.Verify
import Faux.Core.Places
import Faux.WeaveSugar

namespace Faux.Core
open Lean

abbrev Env := List (String × Json)
structure EventValue where
  type : Id
  data : Json
structure Launch where
  target : Id
  args : Env := []
  metered : Bool := false
  deriving Inhabited
structure Work extends Heap where
  frame : Nat := 0
  registries : List (Id × Env) := []
  timers : List (Nat × Launch) := []
  visibleEvents : List EventValue := []
  pendingEvents : List EventValue := []
  inputs : List Json := []
  cursors : Table Nat (List (Nat × List (Id × Nat))) := []
  started : List Launch := []
  fuel : Nat := 5000000
  budget : Nat := 10000000
  deriving Inhabited
structure Fault where
  message : String
  owner : Id
  site : Source
  deriving Inhabited
inductive Signal where
  | fault (info : Fault) | returned (v : Json)
  | broken (depth : Nat) | continued (depth : Nat)
inductive Segment (α : Type) where
  | done (value : α) (state : Work)
  | sleep (state : Work) (resume : Work → Segment α)

def Segment.bind (result : Segment α) (f : α → Work → Segment β) : Segment β := match result with
  | .done x st => f x st
  | .sleep st k => .sleep st (fun fresh => (k fresh).bind f)

abbrev Process (α : Type) := Work → Segment α
instance : Monad Process where
  pure x := fun st => .done x st
  bind m f := fun st => (m st).bind f
abbrev Eval := ExceptT Signal Process
def readWork : Eval Work := fun st => .done (.ok st) st
def changeWork (f : Work → Work) : Eval Unit := fun st => .done (.ok ()) (f st)
def pause : Eval Unit := fun st => .sleep st (fun fresh => .done (.ok ()) fresh)
def abortAt (id : Id) (n : Node) (msg : String) : Eval α := throw (.fault ⟨msg,id,n.site⟩)
def checkedAt (id : Id) (n : Node) (m : Check α) : Eval α := match m with
  | .ok v => pure v | .error msg => abortAt id n msg
def boundary (m : Eval Json) : Eval Json := try m catch
  | .returned v => pure v | other => throw other

def charge (id : Id) (n : Node) (metered : Bool) : Eval Unit := do
  let st ← readWork
  if st.budget == 0 then abortAt id n "abandoned"
  if metered && st.fuel == 0 then abortAt id n "fuel-exhausted"
  changeWork fun s => {s with budget := s.budget-1, fuel := if metered then s.fuel-1 else s.fuel}

def iterations (body : Eval Json) (back exhausted : Eval Unit) : Nat → Eval Json
  | 0 => do exhausted; return .null
  | limit+1 => do
    let finish ← try let _ ← body; pure false catch
      | .broken 0 => pure true | .broken (depth+1) => throw (.broken depth)
      | .continued 0 => pure false | .continued (depth+1) => throw (.continued depth)
      | other => throw other
    if finish then return .null
    back
    iterations body back exhausted limit

abbrev Down := Env → Bool → Eval Json
structure Cursor where
  owner : Id
  body : Body
  env : Env
  metered : Bool
  downstream : Option Down := none
  addresses : List (String × Place) := []

def matchDepth : Nat → Pattern → Json → Bool
  | 0, _, _ => false
  | fuel+1, pat, v => match pat with
  | .any | .bind _ => true | .literal x => v == x
  | .tuple pats => (v.getArr?.toOption.map Array.toList).any fun xs => xs.length == pats.length && (pats.zip xs).all (fun (p,x) => matchDepth fuel p x)
  | .tag name pats => (v.getObjValAs? String "tag").toOption == some name &&
    ((v.getObjValAs? (List Json) "args").toOption.any fun xs => xs.length == pats.length && (pats.zip xs).all (fun (p,x) => matchDepth fuel p x))

def matchPat (pat : Pattern) := matchDepth ((toJson pat).compress.length+1) pat

def addressesFor (id : Id) (n : Node) (params : List Slot) (args : Env) : Eval (List (String × Place)) := do
  let mut addresses := []
  for slot in params do
    let value ← checkedAt id n (need (args.lookup slot.key) "missing argument")
    let pos ← match slot.mode with
      | .inout | .ref => checkedAt id n (fromJson? value)
      | _ => do
        let i := (← readWork).serial
        changeWork fun s => {s with cells := put s.cells i value, serial := i+1}
        pure ({root := .slot i} : Place)
    addresses := (slot.key,pos)::addresses
  return addresses

def disjointArgs (id : Id) (n : Node) (params : List Slot) (args : Env) : Eval Unit := do
  let mut previous := []
  for slot in params do
    if slot.mode == .inout then
      let pos ← checkedAt id n (fromJson? (← checkedAt id n (need (args.lookup slot.key) "missing inout")))
      if previous.any (overlaps pos) then abortAt id n "overlapping-inout"
      previous := pos::previous

def transferValue (id : Id) (n : Node) (value : Json) : Eval Json := do
  let pos : Place ← checkedAt id n (fromJson? value)
  let .slot index := pos.root | abortAt id n "cannot move world location"
  unless pos.path.isEmpty do abortAt id n "cannot move projected location"
  let val ← checkedAt id n (need ((← readWork).resolve pos) "already moved")
  changeWork fun s => {s with cells := s.cells.filter (·.1 != index)}
  return val

def modifier (patch : Patch) : Option Faux.Sugar.Modifier := match patch.advice with
  | .add x => some (.add x) | .scale x => some (.scale x)
  | .atLeast x => some (.atLeast x) | .atMost x => some (.atMost x) | _ => none

def adjust (ps : List Patch) (v : Json) (id : Id) (n : Node) : Eval Json := do
  let mods := ps.filterMap modifier
  if mods.isEmpty then return v
  let raw ← checkedAt id n v.getInt?
  let value ← checkedAt id n (need (Faux.Sugar.modify mods raw (-2147483648) 2147483647) "overflow")
  return toJson value

theorem adjustment_order {left right : List Patch} (perm : left.Perm right) (value : Int) :
    Faux.Sugar.modify (left.filterMap modifier) value (-2147483648) 2147483647 =
    Faux.Sugar.modify (right.filterMap modifier) value (-2147483648) 2147483647 :=
  Faux.Sugar.modify_perm (perm.filterMap modifier) ..

def layers (ev : Cursor → String → Eval Json) (id : Id) (node : Node) (hostSlots : List (String × Place)) (bottom : Down) : List Patch → Down
  | [], args, meter => bottom args meter
  | p::rest, args, meter => do
    let nextLayer : Down := fun args meter => do disjointArgs p.id node p.api.params args; layers ev id node hostSlots bottom rest args meter
    let some b := p.body | return ← nextLayer args meter
    let run := fun env => do
      let locals ← addressesFor p.id node p.api.params env
      let captured := hostSlots.map fun (key,pos) => ("host." ++ key,pos)
      boundary (ev ⟨p.id,b,env,true,some nextLayer,locals ++ captured⟩ b.root)
    match p.advice with
    | .around | .replace => run args
    | .before => let _ ← run args; nextLayer args meter
    | .after => let v ← nextLayer args meter; let _ ← run args; return v
    | .map => let v ← nextLayer args meter; run (put args "$result" v)
    | _ => nextLayer args meter

def enter (prog : Program) (ev : Cursor → String → Eval Json) (id : Id) (node : Node)
    (bottom : Down) (args : Env) (meter : Bool) (hostSlots : List (String × Place)) : Eval Json := do
  let ps := ((prog.regions.lookup ⟨id,node.key⟩).map Woven.layers).getD []
  adjust ps (← layers ev id node hostSlots bottom ps args meter) id node

def call (prog : Program) (ev : Cursor → String → Eval Json) (d : Decl) (b : Body) (args : Env) (meter : Bool) : Eval Json := do
  let root := (b.get b.root).toOption.getD default
  disjointArgs d.id root d.api.params args
  let run : Down := fun env paid => do
    let locals ← addressesFor d.id root d.api.params env
    boundary (ev ⟨d.id,b,env,paid || d.id.pkg != prog.host,none,locals⟩ b.root)
  enter prog ev d.id {root with key := "$entry"} run args meter (← addressesFor d.id root d.api.params args)

def evalNode (prog : Program) (ev : Cursor → String → Eval Json) (c : Cursor) (n : Node) : Eval Json := do
  let child := fun i => ev c ((n.edges[i]?.map Edge.child).getD "")
  let children := fun (_ : Unit) => n.edges.mapM fun e => do
    let v ← ev c e.child
    if e.use == .consume then transferValue c.owner n v else pure v
  let checked {α : Type} (result : Check α) := checkedAt c.owner n result
  let operandTy := fun (idx : Nat) => do
    let edge ← checked (need n.edges[idx]? "缺少操作数")
    return (← checked (c.body.get edge.child)).ty
  let initial := fun ty (v : Json) => checked (initialValue prog.ds (prog.ds.length + v.compress.length + 100) ty v)
  let paid := c.metered || c.owner.pkg != prog.host
  let tick := charge c.owner n paid
  match n.op with
  | .lit v => if isNumeric n.ty then checked (numericLiteral n.ty v) else pure v
  | .local k =>
    if let some pos := c.addresses.lookup k then checked (need ((← readWork).resolve pos) "stale position")
    else checked (need (c.env.lookup k) ("uninitialized " ++ k))
  | .localPos k => return toJson (← checked (need (c.addresses.lookup k) "unbound position"))
  | .bind slot | .alias slot =>
    let value ← child 0
    let pos ← if n.op == .alias slot then checked (fromJson? value) else do
      let idx := (← readWork).serial
      changeWork fun s => {s with serial := idx+1, cells := put s.cells idx value}
      pure ({root := .slot idx} : Place)
    ev {c with addresses := put c.addresses slot.key pos} ((n.edges[1]?.map Edge.child).getD "")
  | .block => return (← children ()).getLast?.getD .null
  | .mark _ => child 0
  | .resource id => return toJson ({root := .resource id} : Place)
  | .field _ | .index | .inside =>
    let pos ← checked (fromJson? (← child 0))
    let part ← match n.op with | .field k => pure (.field k) | .inside => pure .inside | _ => do pure (.index (← checked (← child 1).getNat?))
    return toJson (← checked ((← readWork).extend pos part))
  | .load => do
    if n.edges.head?.any (·.use == .probe) then
      let loc ← try pure (some (← child 0)) catch
        | .fault f => if ["stale parent position","absent position","stale root","absent component","dead entity"].contains f.message then pure none else throw (.fault f)
        | other => throw other
      let some loc := loc | return .null
      let pos ← checked (fromJson? loc)
      return ((← readWork).resolve pos).elim .null (fun v => Json.mkObj [("some",v)])
    let pos ← checked (fromJson? (← child 0))
    checked (need ((← readWork).resolve pos) "stale position")
  | .store => do
    let pos ← checked (fromJson? (← child 0)); let value ← child 1
    let heap ← checked ((← readWork).store pos value)
    changeWork fun s => {s with toHeap := heap}; return .null
  | .spawn =>
    tick
    let ent := (← readWork).serial
    changeWork fun s => {s with entities := s.entities ++ [ent], serial := ent+1}
    return toJson ent
  | .query ids =>
    let st ← readWork
    let rows := st.entities.filterMap fun ent => do
      let installs ← ids.mapM fun id => do let (stamp,_) ← st.components.lookup (ent,id); return (id,stamp)
      return (ent,installs)
    changeWork fun s => {s with serial := st.serial+1, cursors := put s.cursors st.serial rows}
    return toJson st.serial
  | .advance =>
    let cursor ← checked (← child 0).getNat?
    let st ← readWork
    let rows ← checked (need (st.cursors.lookup cursor) "unknown cursor")
    let valid := rows.dropWhile fun (ent,stamps) => !(st.entities.contains ent && stamps.all fun (id,stamp) => (st.components.lookup (ent,id)).any (·.1 == stamp))
    changeWork fun s => {s with cursors := put s.cursors cursor valid.tail}
    return valid.head?.elim .null (fun row => Json.mkObj [("some",toJson row.1)])
  | .convert =>
    let v ← child 0
    let src ← operandTy 0
    if isNumeric src && isNumeric n.ty then return ← checked (convertNumeric src n.ty v)
    if n.ty == boolTy && v.getInt?.isOk then return toJson (v != toJson (0 : Int))
    if n.ty == intTy && v.getBool?.isOk then return toJson (if (← checked v.getBool?) then (1 : Int) else 0)
    return v
  | .insert =>
    let pos ← checked (fromJson? (← child 0)); let key ← child 1; let value ← child 2
    let st ← readWork
    let table : List (Json × Json) ← checked (fromJson? (← checked (need (st.resolve pos) "stale map")))
    let heap ← checked (st.store pos (toJson (put table key value)))
    changeWork fun s => {s with toHeap := heap}; return .null
  | .destroy =>
    let ent ← checked (← child 0).getNat?
    unless (← readWork).entities.contains ent do abortAt c.owner n "dead entity"
    changeWork fun s => {s with entities := s.entities.erase ent, components := s.components.filter (·.1.1 != ent)}
    return .null
  | .install id | .remove id | .component id =>
    let ent ← checked (← child 0).getNat?
    let state ← readWork
    unless state.entities.contains ent do abortAt c.owner n "dead entity"
    if n.op == .install id then
      let value ← child 1
      let state ← readWork
      unless state.entities.contains ent do abortAt c.owner n "dead entity"
      changeWork fun s => {s with serial := s.serial+1, components := put s.components (ent,id) (s.serial,value)}
    else
      let (stamp,_) ← checked (need (state.components.lookup (ent,id)) "absent component")
      if n.op == .component id then return toJson ({root := .component ent id stamp} : Place)
      changeWork fun s => {s with components := s.components.filter (·.1 != (ent,id))}
    return .null
  | .branch => if ← checked (← child 0).getBool? then child 1 else child 2
  | .binary name =>
    checked (binaryNumeric name (← operandTy 0) (← child 0) (← child 1))
  | .ret => throw (.returned (← child 0))
  | .brk depth => throw (.broken depth)
  | .cont depth => throw (.continued depth)
  | .loop => iterations (child 0) tick (abortAt c.owner n "abandoned") ((← readWork).budget+1)
  | .yield => pause; return .null
  | .emit =>
    let v ← child 0
    let input ← checked (c.body.get ((n.edges.head?.map Edge.child).getD ""))
    let .named id := input.ty | abortAt c.owner n "event type"
    changeWork fun s => {s with pendingEvents := s.pendingEvents ++ [⟨id,v⟩]}; return .null
  | .events id => return toJson (((← readWork).visibleEvents.filter (·.type == id)).map EventValue.data)
  | .inputs => return toJson (← readWork).inputs
  | .constant id =>
    let decl ← checked (lookup prog.ds id)
    initial decl.api.result (← checked (need decl.initial "constant without value")).value
  | .registryGet id =>
    let key ← checked (← child 0).getStr?
    checked (need (((← readWork).registries.lookup id).bind (List.lookup key)) "unknown registry entry")
  | .construct "record" names =>
    let .named id := n.ty | abortAt c.owner n "record type"
    let d ← checked (lookup prog.ds id)
    let explicit := names.zip (← children ())
    return Json.mkObj (← d.members.mapM fun m => do
      if let some v := explicit.lookup m.name then return (m.name,v)
      return (m.name,← initial m.ty (← checked (need m.initial "缺少字段初值")).value))
  | .construct "array" _ | .construct "tuple" _ => return toJson (← children ())
  | .construct "none" _ => return .null
  | .lift => return Json.mkObj [("some",← child 0)]
  | .arguments p =>
    let xs ← children ()
    let d ← checked (lookup prog.ds p.target)
    let mut args : Env := []
    for (slot,(_,origin)) in d.api.params.zip p.slots do
      let v ← match origin with
      | .arg i => checked (need xs[i + (if p.receiver then 1 else 0)]? "argument")
      | .receiver => checked (need xs.head? "receiver")
      | .defaultValue => do
        let b ← checked (need d.body "default body")
        let prior := d.api.params.takeWhile (·.key != slot.key)
        ev ⟨d.id,b,args,paid,none,← addressesFor d.id n prior args⟩ (← checked (need slot.defaultRoot "default"))
      args := put args slot.key v
    return toJson args
  | .apply p =>
    let args ← checked (fromJson? (← child 0))
    let d ← checked (lookup prog.ds p.target)
    let b ← checked (need d.body "missing function")
    tick
    disjointArgs c.owner n d.api.params args
    enter prog ev c.owner n (call prog ev d b) args paid c.addresses
  | .next names =>
    let mut args := c.env
    for (k,v) in names.zip (← children ()) do args := put args k v
    tick
    (← checked (need c.downstream "next outside layer")) args paid
  | .start p | .schedule p =>
    let xs ← children ()
    let job := Launch.mk p.target (← checked (fromJson? (xs.getLast?.getD .null))) paid
    if n.tick == some .start then
      tick; changeWork fun s => {s with started := s.started ++ [job]}
    else
      let delay ← checked (xs.head?.getD .null).getNat?
      changeWork fun s => {s with timers := s.timers ++ [(s.frame+delay,job)]}
    return .null
  | .construct "variant" [tag] => return Json.mkObj [("tag",toJson tag),("args",toJson (← children ()))]
  | .matchOn pats =>
    let mut value ← child 0
    let input ← checked (c.body.get ((n.edges.head?.map Edge.child).getD ""))
    let candidates := ((prog.regions.lookup ⟨c.owner,n.key⟩).map Woven.layers).getD []
    let members := (match input.ty with | .named id => ((lookup prog.ds id).toOption.map Decl.members).getD [] | _ => [])
    for _ in [0:members.length+1] do
      if let some (_,i) := pats.zipIdx.find? (fun (pat,_) => matchPat pat value) then return ← child (i+1)
      for p in candidates do
        if let .extraCase pat := p.advice then
          if matchPat pat value then
            let b ← checked (need p.body "case body")
            return ← boundary (ev ⟨p.id,b,c.env,true,none,c.addresses⟩ b.root)
      let tag ← checked (value.getObjValAs? String "tag")
      let fallback ← checked (need ((members.find? (·.name == tag)).bind Member.fallback) "nonexhaustive match")
      value := value.setObjVal! "tag" (toJson fallback)
    abortAt c.owner n "fallback cycle"
  | .withScope exits | .deferScope exits =>
    let res ← try pure (.ok (← child 0) : Except Signal Json) catch e => pure (.error e)
    let exit := match res with | .ok _ => Exit.normal | .error (.returned _) => .returned | .error (.broken _) => .broken | .error (.continued _) => .continued | _ => .fault
    if exits.contains exit then let _ ← child 1
    match res with | .ok v => return v | .error e => throw e
  | .register id key =>
    let v ← child 0
    let table := ((← readWork).registries.lookup id).getD []
    if (table.lookup key).isSome then abortAt c.owner n "duplicate registry key"
    changeWork fun s => {s with registries := put s.registries id (put table key v)}
    return .null
  | _ => abortAt c.owner n "unimplemented instruction"

def eval (prog : Program) : Nat → Cursor → String → Eval Json
  | 0, c, key => abortAt c.owner ((c.body.get key).toOption.getD default) "abandoned"
  | depth+1, c, key => do
    let n ← checkedAt c.owner default (c.body.get key)
    let ev := eval prog depth
    if let .apply _ := n.op then evalNode prog ev c n
    else enter prog ev c.owner n (fun args paid => evalNode prog ev {c with env := args, metered := paid} n) c.env c.metered c.addresses

end Faux.Core
