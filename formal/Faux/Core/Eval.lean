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
abbrev Candidate := Nat × List (Id × Nat)
inductive Scan where
  | values (rows : List (List Val))
  | sequence (place : Loc) (offset : Nat) (keys : Option (List Val))
  | rows (terms : List (Id × QueryTerm)) (candidates : List Candidate)
  | pairs (terms : List (Id × QueryTerm)) (first rest : List Candidate)

structure Work extends Heap where
  frame : Nat := 0
  registries : List (Id × Table String Val) := []
  timers : List (Nat × Launch) := []
  visibleEvents : List EventValue := []
  pendingEvents : List EventValue := []
  inputs : List Val := []
  typedInputs : List (Id × Val) := []
  cursors : Table Nat (List (Nat × List (Id × Nat))) := []
  scans : Table Nat (Ty × Scan) := []
  started : List Launch := []
  fuel : Nat := 5000000
  budget : Nat := 10000000
  output : List String := []
  saves : List (String × String) := []
  log : List String := []
  /-- `bind`/`alias` 整句锚点：层把"建立绑定"这一步包在里面，建立出来的位置
  经这里交回给 `evalNode`（层的返回值是层体自己的结果，不能用来带出位置）。 -/
  established : List (String × Loc) := []
  deriving Inhabited
inductive Derivation where
  | layer (patch : Id) (index : Nat) | instanceArgs (types : List Ty)
  /-- 常量调整层：参与合并的每一层都计一次费用。 -/
  | adjust (patch : Id)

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

/-- 类型层的常量值：定点、浮点按位型读，其余取整数。 -/
def constValue (ty : Ty) (value : ConstValue) : Check Val := do
  match value with
  | .bits pattern =>
    return basic (← match floatWidth ty with
      | some width => pure (width.bits (width.fromBits pattern))
      | none => throw "位型常量需要浮点类型")
  | .num mantissa exponent =>
    if ty == .prim "fix" then return intVal (← readFixed (.num ⟨mantissa,exponent⟩))
    if let some width := floatWidth ty then
      return basic (width.bits (← readBinaryFloat width (.num ⟨mantissa,exponent⟩)))
    return intVal (← (← numericLiteral ty (.num ⟨mantissa,exponent⟩)).getInt?)

abbrev Down := Env → Bool → Eval Datum
structure Cursor where
  owner : Id
  body : Body
  env : Env
  metered : Bool
  downstream : Option Down := none
  addresses : List (String × Loc) := []
  window : List Slot := []
  /-- 本次实例化的类型实参，按声明泛型形参的名字查。`constParam` 从这里取值。 -/
  types : List (String × Ty) := []

/-- 当前帧的类型实参上已经成立的约束：调用方泛型形参按 `var` 代入时可以当作已知。 -/
def callerAssumptions (prog : Loaded) (c : Cursor) : List Proof :=
  c.types.flatMap fun (_,ty) =>
    ((prog.ds.find? (fun d => d.generics.any fun g => Generic.name g == tyName ty)).map fun d =>
      d.generics.flatMap fun g => g.bounds.map fun iface => (iface,ty)).getD []
where
  tyName : Ty → String
    | .var name => name
    | _ => ""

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

/-- 常量调整按载入顺序逐层计费用；实际合并是一次高精度计算。
`modifier` 带出条件时，调整只在条件成立时才生效。 -/
def chargeAdjustments (ps : List Patch) (metered : Bool) : Eval Unit := do
  for p in ps do
    if (modifier p).isSome then
      -- 每一层都重新读当前计量；用开头读到的旧值会看不出燃料已用完。
      let st ← readWork
      let blame (α : Type) : Eval α := throw (.fault {
        message := "fuel-exhausted"
        owner := p.id, site := default, key := "$adjust", derivation := [.adjust p.id] })
      if st.budget == 0 then blame Unit
      if metered && st.fuel == 0 then blame Unit
      changeWork fun s => {s with budget := s.budget-1, fuel := if metered then s.fuel-1 else s.fuel}

def adjust (ps : List Patch) (v : Datum) (id : Id) (n : Node) (metered := false) : Eval Datum := do
  let mods := ps.filterMap modifier
  if mods.isEmpty then return v
  chargeAdjustments ps (metered || (ps.any fun p => p.id.pkg != id.pkg))
  return .val (← checkedAt id n (v.value >>= adjustValue mods n.ty))

/-- 按 `{:.*}` 的规则写一个小数：固定位数、尾数后面补零。低位用整数
运算完成，避开了浮点的指数运算。 -/
def formatDecimal (value : Float) (digits : Nat) : String := Id.run do
  if value.isNaN then return "NaN"
  if value.isInf then return if value < 0 then "-inf" else "inf"
  let negative := value < 0
  let unit := Float.ofNat (10 ^ digits)
  let rounded := (value.abs * unit + 0.5).toUInt64.toNat
  let scale := (10 : Nat) ^ digits
  let whole := rounded / scale
  let fraction := rounded % scale
  let sign := if negative then "-" else ""
  if digits == 0 then return sign ++ toString whole
  let padded := String.ofList (List.replicate (digits - (toString fraction).length) '0' ++ (toString fraction).toList)
  return sign ++ toString whole ++ "." ++ padded

/-- 外部 `std.core.format`：整数直接写，定点按 32.32 小数写，浮点按位型写，文本原样。 -/
def formatValue (target : Ty) (digits : Nat) (value : Val) : Check String := do
  if target == .prim "text" then return ← textOf value
  let code ← intOf value
  if let some width := floatWidth target then
    return formatDecimal (width.fromBits code.toNat) digits
  if target == .prim "fix" then
    let negative := code < 0
    let magnitude := if negative then -code else code
    let whole := magnitude / scale
    let fraction := magnitude % scale
    let scaled : Float := Float.ofInt whole + Float.ofInt fraction / Float.ofNat scale.toNat
    return formatDecimal (if negative then -scaled else scaled) digits
  if target == .prim "bool" then return if code == 1 then "true" else "false"
  return toString code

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
  | "std.core","format" =>
    let argument ← value "value"
    let digits ← check (intOf (← value "digits"))
    let text ← check (formatValue (target.api.params.head?.map (fun slot => slot.ty) |>.getD (.prim "text"))
      digits.toNat argument)
    return .val (basic (textCode text))
  | "std.core","abs" =>
    let number ← value "x"
    let negative ← check (binaryNumeric "lt" target.api.result number (intVal 0))
    if negative == boolVal true then return .val (← check (binaryNumeric "sub" target.api.result (intVal 0) number))
    return .val number
  | "std.core","Array.len" | "std.core","Array.first" | "std.core","Array.contains"
  | "std.core","Array.push" | "std.core","Array.pop" | "std.core","Array.clear" =>
    let pos ← receiver
    let items ← check (itemsOf (← positionAt caller node (.read pos) "stale position"))
    match target.id.name with
    | "Array.len" => return .val (intVal items.length)
    | "Array.first" => return .val (items.head?.elim noneVal someVal)
    | "Array.contains" => return .val (boolVal (items.contains (← value "item")))
    | "Array.push" =>
      positionAt caller node (.edit pos (.append (← value "item"))) "stale position"
      return .val unitVal
    | "Array.pop" =>
      let some item := items.getLast? | return .val noneVal
      positionAt caller node (.edit pos (.eraseSeq (items.length-1))) "stale position"
      return .val (someVal item)
    | _ =>
      for index in (List.range items.length).reverse do
        positionAt caller node (.edit pos (.eraseSeq index)) "stale position"
      return .val unitVal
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

theorem adjustment_order {left right : List Patch} (perm : left.Perm right) (ty : Ty) (value : Val) :
    adjustValue (left.filterMap modifier) ty value = adjustValue (right.filterMap modifier) ty value :=
  adjustValue_perm (perm.filterMap modifier) ty value

/-- 字面量的值。装载时按声明的类型预先解码；实例化后才具体的字面量
（比如定长数组里的元素）并不在预先解码的表里，这时按节点类型兜底。 -/
def literalValue (prog : Loaded) (owner : Id) (node : Node) (raw : Json) : Check Val :=
  match prog.literals.lookup ⟨owner,node.key⟩ with
  | some value => pure value
  | none => scalarLiteral node.ty raw

def layers (ev : Cursor → String → Eval Datum) (id : Id) (node : Node) (hostSlots : List (String × Loc)) (bottom : Down) : List Patch → Nat → Down
  | [], _, args, meter => bottom args meter
  | p::rest, layer, args, meter => do
    let nextLayer : Down := fun args meter => layers ev id node hostSlots bottom rest (layer+1) args meter
    let some b := p.body | return ← nextLayer args meter
    let run := fun env => do
      let locals ← addressesFor p.id node p.api.params env
      let captured := hostSlots.map fun (key,pos) => ("host." ++ key,pos)
      derived p.id [.layer p.id layer]
        (boundary p.id (ev ⟨p.id,b,env,true,some nextLayer,locals ++ captured,p.api.params,[]⟩ b.root))
    match p.advice with
    | .around | .replace => run args
    | .before => let _ ← run args; nextLayer args meter
    | .after => let v ← nextLayer args meter; let _ ← run args; return v
    | .map => let v ← nextLayer args meter; run (put args "$result" v)
    | _ => nextLayer args meter

/-- 整句锚点的层补丁。`bind`/`alias` 的整句锚点只包住"求初值并建立绑定"这一步
（规范第 91 行），作用域在层外执行；所以 `eval` 对这两种节点不再套外层的层，
由节点自己的分支在"建立绑定"这一步外面套。其它节点照常返回本锚点上的层。 -/
def anchorLayers (prog : Loaded) (id : Id) (node : Node) : List Patch :=
  match node.op with
  | .bind _ | .alias _ => []
  | _ => ((prog.regions.lookup ⟨id,node.key⟩).map Woven.layers).getD []

def enter (prog : Loaded) (ev : Cursor → String → Eval Datum) (id : Id) (node : Node)
    (bottom : Down) (args : Env) (meter : Bool) (hostSlots : List (String × Loc)) : Eval Datum := do
  let ps := anchorLayers prog id node
  adjust ps (← layers ev id node hostSlots bottom ps 0 args meter) id node

/-- 只用"建立绑定"这一步作为最底层，把本锚点上的层（若有）套在外面。
`bind`/`alias` 的层补丁就是在这里生效的；`next()` 因此只重求初值并重新建立绑定，
不会重跑作用域。层体在自己的补丁声明里求值，所以这里用 `enter` 同一套 `layers`。 -/
def enterBinding (prog : Loaded) (ev : Cursor → String → Eval Datum) (layerHost : Id) (node : Node)
    (bottom : Down) (hostSlots : List (String × Loc)) (args : Env) (meter : Bool) : Eval Datum := do
  let ps := ((prog.regions.lookup ⟨layerHost,node.key⟩).map Woven.layers).getD []
  adjust ps (← layers ev layerHost node hostSlots bottom ps 0 args meter) layerHost node

def call (prog : Loaded) (ev : Cursor → String → Eval Datum) (d : Decl) (b : Body) (args : Env) (meter : Bool)
    (types : List (String × Ty) := []) : Eval Datum := do
  let root := (b.get b.root).toOption.getD default
  disjointArgs d.id root d.api.params args
  let run : Down := fun env paid => do
    let locals ← addressesFor d.id root d.api.params env
    boundary d.id (ev ⟨d.id,b,env,paid || prog.mods.contains d.id.pkg,none,locals,[],types⟩ b.root)
  enter prog ev d.id {root with key := "$entry"} run args meter (← addressesFor d.id root d.api.params args)

inductive RowItem where
  | datum (value : Datum)
  | tuple (items : List RowItem)

private def RowItem.copy (owner : Id) (node : Node) : Nat → RowItem → Eval Val
  | 0, _ => abortAt owner node "游标行嵌套过深"
  | _+1, .datum (.val value) => pure value
  | _+1, .datum (.loc place) => positionAt owner node (.read place) "stale position"
  | _+1, .datum (.args _) => abortAt owner node "游标行不能复制实参包"
  | depth+1, .tuple items => sequence <$> items.mapM (RowItem.copy owner node depth)

def RowItem.bindings (ds : List Decl) (owner : Id) (node : Node) : Nat → Ty → Pattern → RowItem → Eval (Option Env)
  | 0, _, _, _ => abortAt owner node "游标行模式过深"
  | depth+1, ty, pat, item => match pat,item with
    | .any, _ => pure (some [])
    | .bind key, .datum value => pure (some [(key,value)])
    | .bind key, .tuple _ => do return some [(key,.val (← item.copy owner node 3))]
    | .tuple pats, .tuple items => do
      let types ← checkedAt owner node (need (tupleFields ty) "游标行不是元组")
      unless pats.length == items.length && pats.length == types.length do abortAt owner node "游标行分量数不符"
      let mut env := []
      for (sub,t,field) in pats.zip (types.zip items) do
        let some bound ← RowItem.bindings ds owner node depth t sub field | return none
        env := env ++ bound
      return some env
    | _, _ => do
      let branch ← checkedAt owner node (prepareCase ds ty pat)
      return branch.test (← item.copy owner node 3)

private def matchesTerms (st : Work) (entity : Nat) (terms : List (Id × QueryTerm)) : Bool :=
  st.entities.contains entity && terms.all fun (id,term) =>
    let installed := (st.components.lookup (entity,id)).isSome
    match term with | .without => !installed | .optional => true | _ => installed

def candidateLive (st : Work) (terms : List (Id × QueryTerm)) (candidate : Candidate) : Bool :=
  matchesTerms st candidate.1 terms && candidate.2.all fun (id,root) => st.components.lookup (candidate.1,id) == some root

def formRow (owner : Id) (node : Node) (terms : List (Id × QueryTerm)) (candidate : Candidate) : Eval RowItem := do
  let st ← readWork
  let mut items := [RowItem.datum (.val (basic candidate.1))]
  for (id,term) in terms do
    match term with
    | .without => pure ()
    | .optional =>
      let value ← match st.components.lookup (candidate.1,id) with
        | none => pure noneVal
        | some root => do
          let loc ← positionAt owner node (.form root []) "stale root"
          someVal <$> positionAt owner node (.read loc) "stale position"
      items := items ++ [.datum (.val value)]
    | _ =>
      let root ← checkedAt owner node (need (candidate.2.lookup id) "候选缺少必需组件")
      let loc ← positionAt owner node (.form root []) "stale root"
      items := items ++ [.datum (.loc loc)]
  return .tuple items

private def nextPair : List Candidate → List Candidate → (Candidate → Bool) → Option (Candidate × Candidate × List Candidate × List Candidate)
  | [], _, _ => none
  | first::later, rest, live =>
    if live first then
      let valid := rest.dropWhile (fun item => !live item)
      if let second::tail := valid then some (first,second,first::later,tail)
      else nextPair later later.tail live
    else nextPair later later.tail live

private def stepScan (owner : Id) (node : Node) (cursor : Nat) : Eval (Option RowItem) := do
  let st ← readWork
  let (ty,scan) ← checkedAt owner node (need (st.scans.lookup cursor) "游标不存在")
  let save := fun next => changeWork fun world => {world with scans := put world.scans cursor (ty,next)}
  match scan with
  | .values [] => return none
  | .values (row::rest) =>
    save (.values rest)
    let items := row.map (RowItem.datum ∘ Datum.val)
    return some (if let [item] := items then item else .tuple items)
  | .rows terms candidates =>
    let first::rest := candidates.dropWhile (fun item => !candidateLive st terms item) | return none
    save (.rows terms rest)
    return some (← formRow owner node terms first)
  | .pairs terms first rest =>
    let some (a,b,first,rest) := nextPair first rest (candidateLive st terms) | return none
    save (.pairs terms first rest)
    return some (.tuple [← formRow owner node terms a,← formRow owner node terms b])
  | .sequence pos offset keys =>
    let value ← positionAt owner node (.read pos) "stale position"
    save (.sequence pos (offset+1) keys)
    let project := fun loc step => positionAt owner node (.project loc step) "absent position"
    match header value [], keys with
    | some (.sequence size), none =>
      if offset < size then return some (.datum (.loc (← project pos (.idx offset))))
      return none
    | some (.family), some keys =>
      let some key := keys[offset]? | return none
      let item ← project pos (.key (keyCode key))
      return some (.tuple [.datum (.val key),.datum (.loc (← project item (.field "value")))])
    | some (.sequence _), some keys => return keys[offset]?.map (RowItem.datum ∘ Datum.val)
    | _,_ => abortAt owner node "不能遍历此值"

def enterCursorRow (prog : Loaded) (ev : Cursor → String → Eval Datum) (c : Cursor) (n : Node)
    (depth : Nat) (ty : Ty) (pattern : Pattern) (slots : List Slot) (row : RowItem) : Eval Datum := do
  let checked {α : Type} := @checkedAt α c.owner n
  let some bindings ← row.bindings prog.ds c.owner n depth ty pattern | return .val unitVal
  let bindings ← bindings.mapM fun (key,dato) => do
    let slot ← checked (need (slots.find? (·.key == key)) "游标模式槽不存在")
    if let .loc loc := dato then
      if slot.mode == .val then return (key,.val (← positionAt c.owner n (.read loc) "stale position"))
    return (key,dato)
  let addresses ← slots.mapM fun slot => do
    let dato ← checked (need (bindings.lookup slot.key) "游标缺少绑定")
    let loc ← match dato with
      | .loc loc => pure loc
      | .val value =>
        if slot.mode == .inout then abortAt c.owner n "游标值不能作为可写位置"
        allocate c.owner n value
      | _ => abortAt c.owner n "游标行不能绑定实参包"
    return (slot.key,loc)
  let edge ← checked (need n.edges[1]? "游标缺少行体")
  ev {c with addresses := addresses ++ c.addresses} edge.child

/-- 实例化函数体：类型实参代入类型。常量形参不改写成字面量：运行时
`.constParam` 直接从游标的类型实参取值，这与把它换成字面值等价，且不依赖
载入时预先解码的字面量表。 -/
private def instantiateBody (types : List (String × Ty)) (b : Body) : Body :=
  let sub := specialize types
  let plan := fun (p : Plan) => {p with types := p.types.map sub}
  {b with nodes := b.nodes.map fun n => {n with ty := sub n.ty, op := match n.op with
    | .arguments p => .arguments (plan p)
    | .apply p => .apply (plan p)
    | .start p => .start (plan p)
    | .schedule p => .schedule (plan p)
    | op => op}}

def evalNode (prog : Loaded) (ev : Cursor → String → Eval Datum) (c : Cursor) (n : Node) : Eval Datum := do
  let child := fun (i : Nat) => ev c ((n.edges[i]?.map Edge.child).getD "")
  let evalEdge := fun (e : Edge) => do
    let v ← ev c e.child
    if e.use == .consume then transferValue c.owner n v else pure v
  let children := fun (_ : Unit) => n.edges.mapM evalEdge
  let checked {α : Type} (result : Check α) := checkedAt c.owner n result
  let operandTy := fun (idx : Nat) => do
    let edge ← checked (need n.edges[idx]? "缺少操作数")
    return (← checked (c.body.get edge.child)).ty
  let val : Nat → Eval Val := fun i => do checked (← child i).value
  let place : Nat → Eval Loc := fun i => do checked (← child i).place
  let form : Nat → Eval Loc := fun root => positionAt c.owner n (.form root []) "stale root"
  let paid := c.metered || prog.mods.contains c.owner.pkg
  let tick := charge c.owner n paid
  match n.op with
  | .lit raw => return .val (← checked (literalValue prog c.owner n raw))
  | .local k =>
    if let some pos := c.addresses.lookup k then return .val (← positionAt c.owner n (.read pos) "stale position")
    else checked (need (c.env.lookup k) ("uninitialized " ++ k))
  | .localPos k => return .loc (← checked (need (c.addresses.lookup k) "unbound position"))
  | .bind slot | .alias slot =>
    -- 规范第 91 行：整句锚点只包住"求初值并建立绑定"这一步，不包住作用域。
    -- 层的最底层是"求初值 + 建立绑定"；作用域在层全部正常返回后用已建立的绑定执行。
    let initKey := (n.edges[0]?.map Edge.child).getD ""
    let scopeKey := (n.edges[1]?.map Edge.child).getD ""
    let establish : Down := fun _ _ => do
      let pos ← match n.op with
        | .alias _ => place 0
        | .bind _ => do
          let datum ← ev c initKey
          let v ← checked datum.value
          allocate c.owner n v
        | _ => abortAt c.owner n "非绑定节点"
      -- 位置经工作状态交回；层体的返回值只表示层自己的结果。
      changeWork fun s => {s with established := (slot.key,pos) :: s.established}
      return .val unitVal
    let _ ← enterBinding prog ev c.owner n establish c.addresses c.env c.metered
    let pos ← match (← readWork).established.lookup slot.key with
      | some pos => pure pos
      | none => abortAt c.owner n "绑定层没有建立绑定"
    ev {c with addresses := put c.addresses slot.key pos} scopeKey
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
        else if let .app (.app (.prim "orderedMap") _) _ := ty then pure [.key (keyCode key),.field "value"]
        else
          let index ← checked (intOf key)
          if index < 0 then abortAt c.owner n "absent position"
          pure [.idx index.toNat]
    -- 数组下标越界和映射缺键在规范里各有单独的故障类；其余投影仍按位置缺失处理。
    let operandTy? : Option Ty :=
      (c.body.get ((n.edges.head?.map Edge.child).getD "")).toOption.map Node.ty
    let missing := match n.op, operandTy? with
      | .index, some (.app (.app (.prim "map") _) _) => "missing-key"
      | .index, some (.app (.app (.prim "orderedMap") _) _) => "missing-key"
      | .index, _ => "out-of-bounds"
      | _, _ => "absent position"
    return .loc (← path.foldlM (fun loc step => positionAt c.owner n (.project loc step) missing) base)
  | .load => do
    if n.edges.head?.any (·.use == .consume) then return ← transferValue c.owner n (← child 0)
    if n.edges.head?.any (·.use == .probe) then
      let loc ← try pure (some (← child 0)) catch
        | .fault f => if ["stale parent position","absent position","stale root","absent component","dead entity",
            "out-of-bounds","missing-key"].contains f.message then pure none else throw (.fault f)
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
  | .openCursor source =>
    let state ← readWork
    let rowTy ← match source with
      | .inputs id => pure (.named id)
      | .registry id => do pure (tupleTy [.prim "text",(← checked (lookup prog.ds id)).api.result])
      | .sequence => do
        match ← operandTy 0 with
        | .app (.app (.prim "map") key) value | .app (.app (.prim "orderedMap") key) value => pure (tupleTy [key,value])
        | .app (.prim "set") item | .app (.prim "array") item => pure item
        | ty => pure (← checked (need (fixedArray ty) "不能遍历此类型")).1
      | .rows terms pairs => do
        let fields := terms.filterMap fun (id,term) => match term with
          | .without => none | .optional => some (optionTy (.named id)) | _ => some (.named id)
        let row := tupleTy (.prim "entity" :: fields)
        pure (if pairs then tupleTy [row,row] else row)
    let scan : Scan ← match source with
      | .inputs id => pure (.values ((state.typedInputs.filter (·.1 == id)).map fun (_,v) => [v]))
      | .registry id => pure (.values (((state.registries.lookup id).getD []).map fun (key,v) => [basic (textCode key),v]))
      | .sequence => do
        let item ← child 0
        match item with
        | .val value =>
          if let some .family := header value [] then
            let rows ← checked ((mapRows value).mapM fun (_,item) => do
              return (← scalar (view [.field "order"] item), [view [.field "key"] item,view [.field "value"] item]))
            pure (Scan.values ((rows.mergeSort (fun a b => a.1 <= b.1)).map Prod.snd))
          else pure (Scan.values ((← checked (itemsOf value)).map (· :: [])))
        | .loc pos =>
          let value ← positionAt c.owner n (.read pos) "stale position"
          let ty ← operandTy 0
          let keys ← match ty with
            | .app (.prim "set") _ => some <$> checked (itemsOf value)
            | .app (.app (.prim "map") _) _ | .app (.app (.prim "orderedMap") _) _ => do
              let items ← checked ((mapRows value).mapM fun (_,item) => do
                return (← scalar (view [.field "order"] item), view [.field "key"] item))
              pure (some ((items.mergeSort (fun a b => a.1 <= b.1)).map Prod.snd))
            | _ => pure none
          pure (Scan.sequence pos 0 keys)
        | .args _ => abortAt c.owner n "不能遍历实参包"
      | .rows terms pairs =>
        let candidates := state.entities.filterMap fun entity =>
          if matchesTerms state entity terms then
            some (entity,terms.filterMap fun (id,term) =>
              if term == .read || term == .write then (state.components.lookup (entity,id)).map (id,·) else none)
          else none
        pure (if pairs then .pairs terms candidates candidates.tail else .rows terms candidates)
    let state ← readWork
    changeWork fun s => {s with toHeap := s.reserve, scans := put s.scans state.serial (rowTy,scan)}
    return .val (basic state.serial)
  | .advanceRow pattern slots =>
    let cursor ← checked (scalar (← val 0))
    let some row ← stepScan c.owner n cursor | child 2
    let (ty,_) ← checked (need ((← readWork).scans.lookup cursor) "游标不存在")
    enterCursorRow prog ev c n ((toJson pattern).compress.length+1) ty pattern slots row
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
  | .insertKey =>
    let pos ← place 0; let key ← val 1; let value ← val 2
    let code := keyCode key
    let table ← positionAt c.owner n (.read pos) "stale position"
    if (header table [.key code]).isSome then return .val (boolVal false)
    let order ← checked (nextOrder table)
    positionAt c.owner n (.putKey pos code (row order key value)) "表项插入失败"
    return .val (boolVal true)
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
  | .conditions checks =>
    let mut scope := c
    for (condition,index) in checks.zipIdx do
      let edge ← checked (need n.edges[index]? "条件缺少操作数")
      match condition with
      | .test =>
        let value ← checked (← ev scope edge.child).value
        if value != boolVal true then return ← child (checks.length+1)
      | .present _ =>
        let value ← checked (← ev scope edge.child).value
        if (← checked (tagOf value)) != "some" then return ← child (checks.length+1)
        let branch ← checked (need (prog.conditions.lookup (⟨c.owner,n.key⟩,index)) "缺少条件模式")
        let some env := branch.test (view [.arm "some"] value) | return ← child (checks.length+1)
        let addresses ← addressesFor c.owner n branch.slots env
        scope := {scope with addresses := addresses ++ scope.addresses}
      | .probe slot =>
        let result ← try pure (some (← ev scope edge.child)) catch
          | .fault f => if ["stale parent position","absent position","stale root","absent component","dead entity",
              "out-of-bounds","missing-key"].contains f.message then pure none else throw (.fault f)
          | other => throw other
        let some item := result | return ← child (checks.length+1)
        let loc ← checked item.place
        if (← positionAt c.owner n (.probe loc) "stale position").isNone then return ← child (checks.length+1)
        scope := {scope with addresses := put scope.addresses slot.key loc}
    let edge ← checked (need n.edges[checks.length]? "条件缺少成功分支")
    ev scope edge.child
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
  | .entryId _ key => return .val (basic (textCode key))
  | .entryName => return .val (← val 0)
  | .snapshot =>
    let state ← readWork
    let roots := state.resources.map Prod.snd ++ state.components.map Prod.snd
    return .val (sequence (← roots.mapM fun root => do
      let pos ← form root
      positionAt c.owner n (.read pos) "stale position"))
  | .construct "record" names =>
    let .named id := n.ty | abortAt c.owner n "record type"
    let d ← checked (lookup prog.ds id)
    let explicit := names.zip (← checked ((← children ()).mapM Datum.value))
    return .val (product (← d.members.mapM fun m => do
      if let some v := explicit.lookup m.name then return (m.name,v)
      return (m.name,← checked (need (prog.defaults.lookup (id,m.name)) "缺少字段初值"))))
  | .construct "array" _ | .construct "tuple" _ => return .val (sequence (← checked ((← children ()).mapM Datum.value)))
  | .construct "map" [] =>
    let elements ← checked ((← children ()).mapM Datum.value)
    let mut entries : Table Nat Val := []
    for index in [0:elements.length/2] do
      let key ← checked (need elements[2*index]? "表字面量缺少键")
      let value ← checked (need elements[2*index+1]? "表字面量缺少值")
      entries := put entries (keyCode key) (row index key value)
    return .val (family entries)
  | .construct "none" _ => return .val noneVal
  | .lift => return .val (someVal (← val 0))
  | .arguments p =>
    let xs ← children ()
    let d ← checked (resolveTarget prog.ds p c.types (callerAssumptions prog c))
    let mut args : Env := []
    for (slot,(_,origin)) in d.api.params.zip (← checked (completePlan d.api.params p)) do
      let v ← match origin with
      | .arg i => checked (need xs[i + (if p.receiver then 1 else 0)]? "argument")
      | .receiver => checked (need xs.head? "receiver")
      | .defaultValue => do
        let key ← checked (need slot.defaultRoot "缺少默认值根")
        let b ← if d.defaultNodes.isEmpty then checked (need d.body "缺少默认值节点表") else pure ⟨d.defaultNodes,key⟩
        let prior := d.api.params.takeWhile (·.key != slot.key)
        let body := instantiateBody ((genericsOf d).zip p.types) b
        derived d.id (if p.types.isEmpty then [] else [.instanceArgs p.types])
          (ev ⟨d.id,body,args,paid,none,← addressesFor d.id n prior args,[],(d.generics.map Generic.name).zip p.types⟩ key)
      args := put args slot.key v
    return .args args
  | .apply p =>
    let args ← checked (← child 0).bundle
    let assumptions := callerAssumptions prog c
    let (d,subst) ← checked (resolveTargetWith prog.ds p c.types assumptions)
    disjointArgs c.owner n d.api.params args
    tick
    let instantiated := (genericsOf d).zip p.types
    -- 被调帧的类型实参（Rust `vm.rs`）：直接目标用计划里的类型实参，接口方法用实现匹配的
    -- 绑定；两者都是 `resolveTargetWith` 给出的替换。再按 Rust 的做法把关联类型投影化开
    -- （`code.project(ty.instance(top.types))`）后记录，故障站点的 `path` 用它。
    let rules := rulesOf prog.ds
    let frameTypes := subst.map fun (name,ty) => (name,projectTypeKeep rules assumptions ty)
    let derivation := frameTypes.map Prod.snd
    let body ← if let some b := d.body then
        pure (some (instantiateBody instantiated b))
      else pure none
    let run : Down := fun window meter => do
      if let some body := body then
        return ← derived d.id (if derivation.isEmpty then [] else [.instanceArgs derivation])
          (call prog ev (d.instanceFor p) body window meter frameTypes)
      let external : Down := fun values _ => try runExternal c.owner n (d.instanceFor p) values catch
        | .fault f => throw (.fault {f with operation := 2})
        | other => throw other
      enter prog ev d.id {n with key := "$entry"} external window meter (← addressesFor d.id n d.api.params window)
    enter prog ev c.owner n run args paid c.addresses
  | .next names =>
    let mut args := c.env
    for (k,v) in names.zip (← children ()) do args := put args k v
    disjointArgs c.owner n c.window args
    tick
    (← checked (need c.downstream "next outside layer")) args paid
  | .start p | .schedule p =>
    -- 定时动作的编码先存延迟。按源码次序先求动作实参，故障时不再求延迟。
    let xs ← match n.op, n.edges with
      | .schedule _, [delay, args] => do
        let packed ← evalEdge args
        let frames ← evalEdge delay
        pure [frames, packed]
      | _, _ => children ()
    let d ← checked (resolveTarget prog.ds p c.types (callerAssumptions prog c))
    let job := Launch.mk d.id (← checked (← checked (need xs.getLast? "缺少实参包")).bundle) paid
    if n.tick == some .start then
      tick; changeWork fun s => {s with started := s.started ++ [job]}
    else
      let delay ← checked (intOf (← checked (← checked (need xs.head? "缺少延迟")).value))
      if delay < 0 then abortAt c.owner n "延迟不能为负数"
      changeWork fun s => {s with timers := s.timers ++ [(s.frame+delay.toNat,job)]}
    return .val unitVal
  | .construct "variant" [tag] =>
    let payload ← checked ((← children ()).mapM Datum.value)
    return .val (variant tag (match payload with | [] => unitVal | [item] => item | _ => sequence payload))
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
            return ← boundary p.id (ev ⟨p.id,b,c.env,true,none,addresses ++ c.addresses,[],[]⟩ b.root)
      let tag ← checked (tagOf value)
      let member ← checked (need (members.find? (·.name == tag)) "变体不存在")
      let payload := view [.arm tag] value
      if let some tree := member.fallbackTree then
        let parts ← match tree.payload with
          | [] => pure []
          | [_] => pure [payload]
          | _ => checked (itemsOf payload)
        let env := tree.bindPayload parts
        let .named id := input.ty | abortAt c.owner n "回退需要枚举"
        let addresses ← addressesFor tree.decl n (tree.api id).params env
        value ← checked (← ev ⟨tree.decl,tree.body,env,paid,none,addresses,[],[]⟩ tree.body.root).value
      else
        let fallback ← checked (need member.fallback "匹配未穷尽")
        value := variant fallback payload
    abortAt c.owner n "fallback cycle"
  | .constParam name =>
    let some ty := c.types.lookup name | abortAt c.owner n ("缺少常量形参 `" ++ name ++ "`")
    let (base,value) := match ty with
      | .const base value => (base,value)
      | _ => (unitTy,.num 0 0)
    return .val (← checked (constValue base value))
  | .makeFn target =>
    let captured ← children ()
    let values ← captured.mapM fun kid => match kid with
      | .val value => pure value | .loc loc => positionAt c.owner n (.read loc) "stale position"
      | .args _ => abortAt c.owner n "函数值不能捕获实参包"
    -- 存下的函数值带完整的派生身份（派生链不能只存名字，否则调用时找不回原声明）。
    -- 常量形参在形成时已知，直接把值存进函数值；否则挂起后恢复时就丢了它。
    let constants := (c.types.filterMap fun (name,ty) => match ty with
      | .const base value => some (name,base,value) | _ => none)
    -- 类型实参按 Rust 的 `MakeFn` 写进函数值：按当前帧的类型实参代入，再把关联类型投影
    -- 化成具体类型（`vm.rs` 的 `project(ty.instance(top.types))`）。`path`/`types` 的
    -- 转储形状由 `Runner.lean` 决定，这里只负责把值带上。
    let projections := c.types.map fun (_,ty) =>
      projectTypeKeep (rulesOf prog.ds) (callerAssumptions prog c) ty
    return .val (product [("target",basic (textCode target.pkg)),
      ("name",basic (textCode target.name)),
      ("derived",sequence (target.derived.map (basic ∘ textCode))),
      ("types",sequence (projections.map fun ty => basic (textCode (toJson ty).compress))),
      ("constants",sequence (constants.map fun (name,base,value) =>
        product [("name",basic (textCode name)),("ty",basic (textCode (toJson base).compress)),
          ("value",basic (textCode (toJson (ConstValue.encode value)).compress))])),
      ("captures",sequence values)])
  | .callFn =>
    let callee ← checked (← child 0).value
    let target : Id := {
      pkg := ← checked (textOf (view [.field "target"] callee))
      name := ← checked (textOf (view [.field "name"] callee))
      derived := ← checked (itemsOf (view [.field "derived"] callee) >>= fun items => items.mapM textOf) }
    let captured ← checked (itemsOf (view [.field "captures"] callee))
    -- 形成函数值时的类型实参（Rust 的 `MakeFn.types`）。类型可能是常量，必须随函数值存下来，
    -- 否则挂起后恢复、或经装载期就冻结的注册表回来时就读不到。
    let stored ← checked (itemsOf (view [.field "types"] callee) >>= fun items => items.mapM fun item => do
      let encoded ← textOf item
      let parsed ← Json.parse encoded
      fromJson? (α := Ty) parsed)
    -- 形成函数值时的常量形参取值；它们不随调用环境变。
    let constants ← checked (itemsOf (view [.field "constants"] callee) >>= fun items =>
      items.mapM fun item => do
        let name ← textOf (view [.field "name"] item)
        let baseJson ← Json.parse (← textOf (view [.field "ty"] item))
        let base ← fromJson? (α := Ty) baseJson
        let valueJson ← Json.parse (← textOf (view [.field "value"] item))
        let value ← ConstValue.ofJson valueJson
        return (name,(base,value)))
    -- 实参按参数方式传：里面可能是值，也可能是要转交的位置。
    let rest ← ((← children ()).drop 1).mapM fun kid => match kid with
      | .val value => pure (.val value) | .loc loc => pure (.loc loc)
      | .args _ => abortAt c.owner n "函数值实参不能是实参包"
    let d ← checked (lookup prog.ds target)
    let some b := d.body | abortAt c.owner n "函数值目标没有函数体"
    tick
    let values := captured.map (.val) ++ rest
    let slots := d.api.captures ++ d.api.params
    let args : Env := slots.zip values |>.map fun (slot,v) => (slot.key,v)
    -- 类型实参按形成时的值传下去（Rust `vm.rs` 的 `CallFn`: `frame.types = types.0`）；
    -- 旧的制品/样例值里没有 `types` 时退回常量形参表，行为与以前一致。
    let inherited : List (String × Ty) :=
      if stored.isEmpty then constants.map fun (name,(base,value)) => (name,.const base value)
      else (genericsOf d).zip stored
    let run : Down := fun window meter => do
      let addr ← addressesFor d.id n slots window
      -- 与 Rust `run.rs` 的记录方式一致：故障站点的 `path` 先写当前帧的类型实参。
      derived d.id (if inherited.isEmpty then [] else [.instanceArgs (inherited.map Prod.snd)])
        (boundary d.id (ev ⟨d.id,b,window,meter,none,addr,[],inherited⟩ b.root))
    enter prog ev d.id {n with key := "$entry"} run args paid c.addresses
  | .withScope exits | .deferScope exits =>
    let res ← try pure (.ok (← child 0) : Except Signal Datum) catch e => pure (.error e)
    let exit := match res with | .ok _ => Exit.normal | .error (.returned ..) => .returned | .error (.broken _) => .broken | .error (.continued _) => .continued | _ => .fault
    if exit != .fault && exits.contains exit then let _ ← child 1
    match res with | .ok v => return v | .error e => throw e
  | .register id _ | .registerValue id =>
    let (key,v) ← match n.op with
      | .register _ key => pure (key,← val 0)
      | _ => pure (← checked (textOf (← val 0)),← val 1)
    let table := ((← readWork).registries.lookup id).getD []
    if (table.lookup key).isSome then abortAt c.owner n "duplicate registry key"
    changeWork fun s => {s with registries := put s.registries id (put table key v)}
    return .val (if n.ty == unitTy then unitVal else basic (textCode key))
  | _ => abortAt c.owner n "unimplemented instruction"

def eval (prog : Loaded) : Nat → Cursor → String → Eval Datum
  | 0, c, key => abortAt c.owner ((c.body.get key).toOption.getD default) "abandoned"
  | depth+1, c, key => do
    let n ← checkedAt c.owner default (c.body.get key)
    let ev := eval prog depth
    if let .apply _ := n.op then evalNode prog ev c n
    else enter prog ev c.owner n (fun args paid => evalNode prog ev {c with env := args, metered := paid} n) c.env c.metered c.addresses

end Faux.Core
