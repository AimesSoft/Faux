import Faux.Core.Verify
import Faux.Core.Loaded
import Faux.WeaveSugar

namespace Faux.Core
open Lean

structure EventValue where
  type : Id
  data : Val
structure Launch where
  target : Id
  args : Env := []
  metered : Bool := false
  deriving Inhabited
structure Work extends Heap where
  frame : Nat := 0
  registries : List (Id × Table String Val) := []
  timers : List (Nat × Launch) := []
  visibleEvents : List EventValue := []
  pendingEvents : List EventValue := []
  inputs : List Val := []
  cursors : Table Nat (List (Nat × List (Id × Nat))) := []
  started : List Launch := []
  fuel : Nat := 5000000
  budget : Nat := 10000000
  output : List String := []
  saves : List (String × String) := []
  log : List String := []
  deriving Inhabited
inductive Derivation where
  | layer (patch : Id) (index : Nat) | instanceArgs (types : List Ty)

structure Fault where
  message : String
  owner : Id
  site : Source
  key : String := ""
  operation : Nat := 0
  segment : Nat := 0
  derivation : List Derivation := []
  deriving Inhabited
inductive Signal where
  | fault (info : Fault) | returned (owner : Id) (v : Datum)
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
def abortAt (id : Id) (n : Node) (msg : String) (operation := 0) : Eval α :=
  throw (.fault {message := msg, owner := id, site := n.site, key := n.key, operation})
def checkedAt (id : Id) (n : Node) (m : Check α) : Eval α := match m with
  | .ok v => pure v | .error msg => abortAt id n msg
def boundary (owner : Id) (m : Eval Datum) : Eval Datum := try m catch
  | .returned target v => if target == owner then pure v else throw (.returned target v)
  | other => throw other

def derived (owner : Id) (path : List Derivation) (run : Eval Datum) : Eval Datum := try run catch
  | .fault info => throw (.fault (if info.owner == owner && info.derivation.isEmpty then {info with derivation := path} else info))
  | other => throw other

def charge (id : Id) (n : Node) (metered : Bool) : Eval Unit := do
  let st ← readWork
  let operation := if n.tick == some .call || n.tick == some .next then 1 else 0
  if st.budget == 0 then abortAt id n "abandoned" operation
  if metered && st.fuel == 0 then abortAt id n "fuel-exhausted" operation
  changeWork fun s => {s with budget := s.budget-1, fuel := if metered then s.fuel-1 else s.fuel}

def loopStep (body : Eval Datum) (back : Eval Unit) : Eval Bool := do
    let finish ← try let _ ← body; pure false catch
      | .broken 0 => pure true | .broken (depth+1) => throw (.broken depth)
      | .continued 0 => pure false | .continued (depth+1) => throw (.continued depth)
      | other => throw other
    unless finish do back
    return finish

def iterations (step : Eval Bool) (exhausted : Eval Datum) : Nat → Work → Segment (Except Signal Datum)
  | 0, state => exhausted state
  | limit+1, state => match step state with
    | .done (.ok false) fresh => iterations step exhausted limit fresh
    | .done (.ok true) fresh => .done (.ok (.val unitVal)) fresh
    | .done (.error signal) fresh => .done (.error signal) fresh
    | .sleep fresh resume => .sleep fresh (fun next => (resume next).bind fun result after => match result with
      | .ok false => iterations step exhausted limit after
      | .ok true => .done (.ok (.val unitVal)) after
      | .error signal => .done (.error signal) after)

abbrev Down := Env → Bool → Eval Datum
structure Cursor where
  owner : Id
  body : Body
  env : Env
  metered : Bool
  downstream : Option Down := none
  addresses : List (String × Loc) := []
  window : List Slot := []

@[inline] def positionAt (id : Id) (node : Node) (op : PositionOp α) (message : String) : Eval α := fun work =>
  match work.perform op with
  | none => abortAt id node message 0 work
  | some (result,heap) => .done (.ok result) {work with toHeap := heap}

def positionResult : Segment (Except Signal α) → Option (α × Machines)
  | .done (.ok result) work => some (result,work.machines)
  | _ => none

theorem eval_position_correspondence (work : Work) : ∃ world, PositionTrace work.serial work.machines world ∧
    ∀ {α} (op : PositionOp α) (id : Id) (node : Node) (message : String),
      positionResult (positionAt id node op message work) =
        (op.spec world).map (fun (result,next) => (result,implement next)) := by
  obtain ⟨world,trace,agrees⟩ := heap_correspondence work.toHeap
  refine ⟨world,trace,fun op id node message => ?_⟩
  rw [← agrees op]
  cases hit : work.perform op <;> simp [positionAt,hit,abortAt,positionResult] <;> rfl

def allocate (id : Id) (n : Node) (value : Val) : Eval Loc := do
  let state ← readWork
  let heap := state.localCell value
  changeWork fun world => {world with toHeap := heap}
  positionAt id n (.form state.serial []) "新槽缺少根"

def addressesFor (id : Id) (n : Node) (params : List Slot) (args : Env) : Eval (List (String × Loc)) := do
  let mut addresses := []
  for slot in params do
    let value ← checkedAt id n (need (args.lookup slot.key) "missing argument")
    let pos ← match slot.mode with
      | .inout | .ref => checkedAt id n value.place
      | _ => do
        allocate id n (← checkedAt id n value.value)
    addresses := (slot.key,pos)::addresses
  return addresses

def disjointArgs (id : Id) (n : Node) (params : List Slot) (args : Env) : Eval Unit := do
  let mut previous := []
  for slot in params do
    if slot.mode == .inout then
      let pos ← checkedAt id n (← checkedAt id n (need (args.lookup slot.key) "missing inout")).place
      if ← previous.anyM (fun other => positionAt id n (.overlap pos other) "重叠判定失败") then abortAt id n "overlapping-inout"
      previous := pos::previous

def transferValue (id : Id) (n : Node) (datum : Datum) : Eval Datum := do
  let pos ← checkedAt id n datum.place
  let state ← readWork
  unless state.cells.contains pos.root && pos.path.isEmpty do abortAt id n "只能消耗局部根"
  let val ← positionAt id n (.read pos) "already moved"
  changeWork fun s => {s with toHeap := {s.retire pos.root with cells := s.cells.erase pos.root}}
  return .val val

def modifier (patch : Patch) : Option Faux.Sugar.Modifier := match patch.advice with
  | .add x => some (.add x) | .scale x => some (.scale x)
  | .atLeast x => some (.atLeast x) | .atMost x => some (.atMost x) | _ => none

def adjust (ps : List Patch) (v : Datum) (id : Id) (n : Node) : Eval Datum := do
  let mods := ps.filterMap modifier
  if mods.isEmpty then return v
  let raw ← checkedAt id n (intOf (← checkedAt id n v.value))
  let fmt ← checkedAt id n (need (intFormat n.ty) "调整需要整数类型")
  let value ← checkedAt id n (need (Faux.Sugar.modify mods raw fmt.lower fmt.upper) "overflow")
  return .val (intVal value)

def runExternal (caller : Id) (node : Node) (target : Decl) (values : Env) : Eval Datum := do
  let check {α : Type} (result : Check α) := checkedAt caller node result
  let arg := fun key => check (need (values.lookup key) ("外部调用缺少参数：" ++ key))
  let value := fun key => do check (← arg key).value
  let receiver := do check (← arg "self").place
  match target.id.pkg,target.id.name with
  | "std.core","print" =>
    let line ← check (textOf (← value "line"))
    changeWork fun state => {state with output := state.output ++ [line]}
    return .val unitVal
  | "std.shell","SaveSlot.custom" => arg "path"
  | "std.shell","save_ticket" => arg "slot"
  | "std.shell","write_save" =>
    let issued ← check (textOf (← value "ticket"))
    let slot ← check (textOf (← value "slot"))
    changeWork fun state => {state with saves := state.saves ++ [(issued,slot)]}
    return .val unitVal
  | "std.core","abs" =>
    let number ← value "x"
    let negative ← check (binaryNumeric "lt" target.api.result number (intVal 0))
    if negative == boolVal true then return .val (← check (binaryNumeric "sub" target.api.result (intVal 0) number))
    return .val number
  | "std.core","Map.has" | "std.core","Map.len" | "std.core","Map.remove"
  | "std.core","OrderedMap.has" | "std.core","OrderedMap.len" | "std.core","OrderedMap.remove" =>
    let pos ← receiver
    let table ← positionAt caller node (.read pos) "stale position"
    if target.id.name.endsWith ".len" then return .val (intVal (mapRows table).length)
    let key := keyCode (← value "key")
    let present := (header table [.key key]).isSome
    if target.id.name.endsWith ".has" then return .val (boolVal present)
    unless present do return .val noneVal
    positionAt caller node (.edit pos (.eraseKey key)) "删除表项失败"
    return .val (someVal (view [.key key,.field "value"] table))
  | "std.core","Set.len" | "std.core","Set.has" | "std.core","Set.insert" | "std.core","Set.remove" =>
    let pos ← receiver
    let items ← check (itemsOf (← positionAt caller node (.read pos) "stale position"))
    if target.id.name == "Set.len" then return .val (intVal items.length)
    let item ← value "item"
    let code := keyCode item
    let index := items.findIdx (fun member => keyCode member == code)
    let present := index < items.length
    if target.id.name == "Set.has" then return .val (boolVal present)
    let insert := target.id.name == "Set.insert"
    if present == insert then return .val (boolVal false)
    positionAt caller node (.edit pos (if insert then .append item else .eraseSeq index)) "集合编辑失败"
    return .val (boolVal true)
  | _,_ => abortAt caller node ("未提供外部函数：" ++ target.id.label) 2

theorem adjustment_order {left right : List Patch} (perm : left.Perm right) (value : Int) :
    Faux.Sugar.modify (left.filterMap modifier) value (-2147483648) 2147483647 =
    Faux.Sugar.modify (right.filterMap modifier) value (-2147483648) 2147483647 :=
  Faux.Sugar.modify_perm (perm.filterMap modifier) ..

def layers (ev : Cursor → String → Eval Datum) (id : Id) (node : Node) (hostSlots : List (String × Loc)) (bottom : Down) : List Patch → Nat → Down
  | [], _, args, meter => bottom args meter
  | p::rest, layer, args, meter => do
    let nextLayer : Down := fun args meter => layers ev id node hostSlots bottom rest (layer+1) args meter
    let some b := p.body | return ← nextLayer args meter
    let run := fun env => do
      let locals ← addressesFor p.id node p.api.params env
      let captured := hostSlots.map fun (key,pos) => ("host." ++ key,pos)
      derived p.id [.layer p.id layer]
        (boundary p.id (ev ⟨p.id,b,env,true,some nextLayer,locals ++ captured,p.api.params⟩ b.root))
    match p.advice with
    | .around | .replace => run args
    | .before => let _ ← run args; nextLayer args meter
    | .after => let v ← nextLayer args meter; let _ ← run args; return v
    | .map => let v ← nextLayer args meter; run (put args "$result" v)
    | _ => nextLayer args meter

def enter (prog : Loaded) (ev : Cursor → String → Eval Datum) (id : Id) (node : Node)
    (bottom : Down) (args : Env) (meter : Bool) (hostSlots : List (String × Loc)) : Eval Datum := do
  let ps := ((prog.regions.lookup ⟨id,node.key⟩).map Woven.layers).getD []
  adjust ps (← layers ev id node hostSlots bottom ps 0 args meter) id node

def call (prog : Loaded) (ev : Cursor → String → Eval Datum) (d : Decl) (b : Body) (args : Env) (meter : Bool) : Eval Datum := do
  let root := (b.get b.root).toOption.getD default
  disjointArgs d.id root d.api.params args
  let run : Down := fun env paid => do
    let locals ← addressesFor d.id root d.api.params env
    boundary d.id (ev ⟨d.id,b,env,paid || d.id.pkg != prog.host,none,locals,[]⟩ b.root)
  enter prog ev d.id {root with key := "$entry"} run args meter (← addressesFor d.id root d.api.params args)

def evalNode (prog : Loaded) (ev : Cursor → String → Eval Datum) (c : Cursor) (n : Node) : Eval Datum := do
  let child := fun (i : Nat) => ev c ((n.edges[i]?.map Edge.child).getD "")
  let children := fun (_ : Unit) => n.edges.mapM fun e => do
    let v ← ev c e.child
    if e.use == .consume then transferValue c.owner n v else pure v
  let checked {α : Type} (result : Check α) := checkedAt c.owner n result
  let operandTy := fun (idx : Nat) => do
    let edge ← checked (need n.edges[idx]? "缺少操作数")
    return (← checked (c.body.get edge.child)).ty
  let val : Nat → Eval Val := fun i => do checked (← child i).value
  let place : Nat → Eval Loc := fun i => do checked (← child i).place
  let form : Nat → Eval Loc := fun root => positionAt c.owner n (.form root []) "stale root"
  let paid := c.metered || c.owner.pkg != prog.host
  let tick := charge c.owner n paid
  match n.op with
  | .lit _ => return .val (← checked (need (prog.literals.lookup ⟨c.owner,n.key⟩) "缺少已解码的字面量"))
  | .local k =>
    if let some pos := c.addresses.lookup k then return .val (← positionAt c.owner n (.read pos) "stale position")
    else checked (need (c.env.lookup k) ("uninitialized " ++ k))
  | .localPos k => return .loc (← checked (need (c.addresses.lookup k) "unbound position"))
  | .bind slot | .alias slot =>
    let pos ← if n.op == .alias slot then place 0 else allocate c.owner n (← val 0)
    ev {c with addresses := put c.addresses slot.key pos} ((n.edges[1]?.map Edge.child).getD "")
  | .block => return (← children ()).getLast?.getD (.val unitVal)
  | .mark _ => child 0
  | .resource id => return .loc (← form (← checked (need ((← readWork).resources.lookup id) "stale root")))
  | .field _ | .index | .inside =>
    let base ← place 0
    let path : Path ← match n.op with
      | .field name => pure [.field name] | .inside => pure [.arm "some"]
      | _ => do
        let ty ← operandTy 0
        let key ← val 1
        if let .app (.app (.prim "map") _) _ := ty then pure [.key (keyCode key),.field "value"]
        else
          let index ← checked (intOf key)
          if index < 0 then abortAt c.owner n "absent position"
          pure [.idx index.toNat]
    return .loc (← path.foldlM (fun loc step => positionAt c.owner n (.project loc step) "absent position") base)
  | .load => do
    if n.edges.head?.any (·.use == .probe) then
      let loc ← try pure (some (← child 0)) catch
        | .fault f => if ["stale parent position","absent position","stale root","absent component","dead entity"].contains f.message then pure none else throw (.fault f)
        | other => throw other
      let some loc := loc | return .val noneVal
      let pos ← checked loc.place
      return .val ((← positionAt c.owner n (.probe pos) "stale position").elim noneVal someVal)
    let pos ← place 0
    return .val (← positionAt c.owner n (.read pos) "stale position")
  | .store => do
    let pos ← place 0
    let value ← val 1
    positionAt c.owner n (.edit pos (.assign value)) "stale position"
    return .val unitVal
  | .spawn =>
    tick
    let ent := (← readWork).nextEntity
    changeWork fun s => {s with entities := s.entities ++ [ent], nextEntity := ent+1}
    return .val (basic ent)
  | .query ids =>
    let st ← readWork
    let rows := st.entities.filterMap fun ent => do
      let installs ← ids.mapM fun id => do let stamp ← st.components.lookup (ent,id); return (id,stamp)
      return (ent,installs)
    changeWork fun s => {s with toHeap := st.reserve, cursors := put s.cursors st.serial rows}
    return .val (basic st.serial)
  | .advance =>
    let cursor ← checked (scalar (← val 0))
    let st ← readWork
    let rows ← checked (need (st.cursors.lookup cursor) "unknown cursor")
    let valid := rows.dropWhile fun (ent,stamps) => !(st.entities.contains ent && stamps.all fun (id,stamp) => (st.components.lookup (ent,id)) == some stamp)
    changeWork fun s => {s with cursors := put s.cursors cursor valid.tail}
    return .val (valid.head?.elim noneVal (fun item => someVal (basic item.1)))
  | .convert =>
    let v ← val 0
    let src ← operandTy 0
    if isNumeric src && isNumeric n.ty then return .val (← checked (convertNumeric src n.ty v))
    if n.ty == boolTy && src == intTy then return .val (boolVal ((← checked (intOf v)) != 0))
    if n.ty == intTy && src == boolTy then return .val (intVal (← checked (scalar v)))
    return .val v
  | .insert =>
    let pos ← place 0; let key ← val 1; let value ← val 2
    let code := keyCode key
    let table ← positionAt c.owner n (.read pos) "stale position"
    let order ← checked (if (header table [.key code]).isSome then scalar (view [.key code,.field "order"] table) else nextOrder table)
    let entry := row order key value
    positionAt c.owner n (.putKey pos code entry) "表项赋值失败"
    return .val unitVal
  | .destroy =>
    let ent ← checked (scalar (← val 0))
    unless (← readWork).entities.contains ent do abortAt c.owner n "dead entity"
    changeWork fun s =>
      let heap := (s.components.filter (·.1.1 == ent)).foldl (fun h item => h.removeComponent ent item.1.2) s.toHeap
      {s with toHeap := {heap with entities := heap.entities.erase ent}}
    return .val unitVal
  | .install id | .remove id | .component id =>
    let ent ← checked (scalar (← val 0))
    let state ← readWork
    unless state.entities.contains ent do abortAt c.owner n "dead entity"
    if n.op == .install id then
      let value ← val 1
      let state ← readWork
      unless state.entities.contains ent do abortAt c.owner n "dead entity"
      changeWork fun s => {s with toHeap := s.install ent id value}
    else
      let stamp ← checked (need (state.components.lookup (ent,id)) "absent component")
      if n.op == .component id then return .loc (← form stamp)
      changeWork fun s => {s with toHeap := s.removeComponent ent id}
    return .val unitVal
  | .branch => if (← checked (scalar (← val 0))) == 1 then child 1 else child 2
  | .binary name =>
    return .val (← checked (binaryNumeric name (← operandTy 0) (← val 0) (← val 1)))
  | .ret => throw (.returned c.owner (← child 0))
  | .brk depth => throw (.broken depth)
  | .cont depth => throw (.continued depth)
  | .loop =>
    let edge ← checked (need n.edges.head? "循环缺少循环体")
    let body ← checked (c.body.get edge.child)
    if body.op == .block && body.edges.isEmpty && ((prog.regions.lookup ⟨c.owner,body.key⟩).all (·.layers.isEmpty)) then
      let state ← readWork
      let backs := if paid then min state.budget state.fuel else state.budget
      changeWork fun st => {st with budget := st.budget-backs, fuel := if paid then st.fuel-backs else st.fuel}
      tick
      return .val unitVal
    iterations (loopStep (child 0) tick) (abortAt c.owner n "abandoned") ((← readWork).budget+1)
  | .yield => pause; return .val unitVal
  | .emit =>
    let v ← val 0
    let input ← checked (c.body.get ((n.edges.head?.map Edge.child).getD ""))
    let .named id := input.ty | abortAt c.owner n "event type"
    changeWork fun s => {s with pendingEvents := s.pendingEvents ++ [⟨id,v⟩]}; return .val unitVal
  | .events id => return .val (sequence (((← readWork).visibleEvents.filter (·.type == id)).map EventValue.data))
  | .inputs => return .val (sequence (← readWork).inputs)
  | .constant id =>
    return .val (← checked (need (prog.constants.lookup id) "缺少常量值"))
  | .registryGet id =>
    let key ← checked (textOf (← val 0))
    return .val (← checked (need (((← readWork).registries.lookup id).bind (List.lookup key)) "unknown registry entry"))
  | .construct "record" names =>
    let .named id := n.ty | abortAt c.owner n "record type"
    let d ← checked (lookup prog.ds id)
    let explicit := names.zip (← checked ((← children ()).mapM Datum.value))
    return .val (product (← d.members.mapM fun m => do
      if let some v := explicit.lookup m.name then return (m.name,v)
      return (m.name,← checked (need (prog.defaults.lookup (id,m.name)) "缺少字段初值"))))
  | .construct "array" _ | .construct "tuple" _ => return .val (sequence (← checked ((← children ()).mapM Datum.value)))
  | .construct "none" _ => return .val noneVal
  | .lift => return .val (someVal (← val 0))
  | .arguments p =>
    let xs ← children ()
    let d ← checked (lookup prog.ds p.target)
    let mut args : Env := []
    for (slot,(_,origin)) in d.api.params.zip (← checked (completePlan d.api.params p)) do
      let v ← match origin with
      | .arg i => checked (need xs[i + (if p.receiver then 1 else 0)]? "argument")
      | .receiver => checked (need xs.head? "receiver")
      | .defaultValue => do
        let key ← checked (need slot.defaultRoot "缺少默认值根")
        let b ← if d.defaultNodes.isEmpty then checked (need d.body "缺少默认值节点表") else pure ⟨d.defaultNodes,key⟩
        let prior := d.api.params.takeWhile (·.key != slot.key)
        ev ⟨d.id,b,args,paid,none,← addressesFor d.id n prior args,[]⟩ key
      args := put args slot.key v
    return .args args
  | .apply p =>
    let args ← checked (← child 0).bundle
    let d ← checked (lookup prog.ds p.target)
    disjointArgs c.owner n d.api.params args
    tick
    let run : Down := fun window meter => do
      if let some body := d.body then
        return ← derived d.id (if p.types.isEmpty then [] else [.instanceArgs p.types]) (call prog ev d body window meter)
      let external : Down := fun values _ => runExternal c.owner n (d.instanceFor p) values
      enter prog ev d.id {n with key := "$entry"} external window meter (← addressesFor d.id n d.api.params window)
    enter prog ev c.owner n run args paid c.addresses
  | .next names =>
    let mut args := c.env
    for (k,v) in names.zip (← children ()) do args := put args k v
    disjointArgs c.owner n c.window args
    tick
    (← checked (need c.downstream "next outside layer")) args paid
  | .start p | .schedule p =>
    let xs ← children ()
    let job := Launch.mk p.target (← checked (← checked (need xs.getLast? "缺少实参包")).bundle) paid
    if n.tick == some .start then
      tick; changeWork fun s => {s with started := s.started ++ [job]}
    else
      let delay ← checked (intOf (← checked (← checked (need xs.head? "缺少延迟")).value))
      if delay < 0 then abortAt c.owner n "延迟不能为负数"
      changeWork fun s => {s with timers := s.timers ++ [(s.frame+delay.toNat,job)]}
    return .val unitVal
  | .construct "variant" [tag] => return .val (variant tag ((← checked ((← children ()).mapM Datum.value)).head?.getD unitVal))
  | .matchOn _ =>
    let mut value ← val 0
    let input ← checked (c.body.get ((n.edges.head?.map Edge.child).getD ""))
    let cases ← checked (need (prog.cases.lookup ⟨c.owner,n.key⟩) "缺少已装载的模式")
    let candidates := ((prog.regions.lookup ⟨c.owner,n.key⟩).map Woven.layers).getD []
    let members := (match input.ty with | .named id => ((lookup prog.ds id).toOption.map Decl.members).getD [] | _ => [])
    for _ in [0:members.length+1] do
      for (branch,index) in cases.zipIdx do
        if let some env := branch.test value then
          let slots := branch.slots
          let addresses ← addressesFor c.owner n slots env
          let edge ← checked (need n.edges[index+1]? "匹配分支缺少体")
          return ← ev {c with addresses := addresses ++ c.addresses} edge.child
      for p in candidates do
        if let .extraCase _ := p.advice then
          let branch ← checked (need (prog.extra.lookup p.id) "缺少已装载的附加模式")
          if let some env := branch.test value then
            let b ← checked (need p.body "case body")
            let slots := branch.slots
            let addresses ← addressesFor p.id n slots env
            return ← boundary p.id (ev ⟨p.id,b,c.env,true,none,addresses ++ c.addresses,[]⟩ b.root)
      let tag ← checked (tagOf value)
      let fallback ← checked (need ((members.find? (·.name == tag)).bind Member.fallback) "nonexhaustive match")
      value := variant fallback (view [.arm tag] value)
    abortAt c.owner n "fallback cycle"
  | .withScope exits | .deferScope exits =>
    let res ← try pure (.ok (← child 0) : Except Signal Datum) catch e => pure (.error e)
    let exit := match res with | .ok _ => Exit.normal | .error (.returned ..) => .returned | .error (.broken _) => .broken | .error (.continued _) => .continued | _ => .fault
    if exit != .fault && exits.contains exit then let _ ← child 1
    match res with | .ok v => return v | .error e => throw e
  | .register id key =>
    let v ← val 0
    let table := ((← readWork).registries.lookup id).getD []
    if (table.lookup key).isSome then abortAt c.owner n "duplicate registry key"
    changeWork fun s => {s with registries := put s.registries id (put table key v)}
    return .val unitVal
  | _ => abortAt c.owner n "unimplemented instruction"

def eval (prog : Loaded) : Nat → Cursor → String → Eval Datum
  | 0, c, key => abortAt c.owner ((c.body.get key).toOption.getD default) "abandoned"
  | depth+1, c, key => do
    let n ← checkedAt c.owner default (c.body.get key)
    let ev := eval prog depth
    if let .apply _ := n.op then evalNode prog ev c n
    else enter prog ev c.owner n (fun args paid => evalNode prog ev {c with env := args, metered := paid} n) c.env c.metered c.addresses

end Faux.Core
