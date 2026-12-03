import Faux.Core.Numeric
import Faux.Core.Instances

namespace Faux.Core
open Lean

abbrev Check := Except String
def require (ok : Bool) (msg : String) : Check Unit := unless ok do throw msg
def distinct [BEq α] (xs : List α) := xs.eraseDups.length == xs.length
def lookup (ds : List Decl) (id : Id) := need (ds.find? (·.id == id)) ("unknown declaration " ++ id.label)
def Body.get (b : Body) (key : String) := need (b.nodes.find? (·.key == key)) ("unknown node " ++ key)
def unitTy := Ty.prim "unit"
def intTy := Ty.prim "i32"
def boolTy := Ty.prim "bool"
def arrayTy := Ty.app (.prim "array")
def optionTy := Ty.app (.prim "optional")
def entryTy (id : Id) := Ty.app (.prim "Id") (.named id)
/-- 定长数组的元素类型。长度可以是常量、旧制 `prim "数字"`、或常量形参。 -/
def fixedArrayElement (ty : Ty) : Option Ty := do
  let .app (.app (.prim "fixedArray") element) _ := ty | none
  return element

/-- 定长数组长度已知时取出来：常量形参在按声明正在检查的体里并不已知。 -/
def arrayLength (ty : Ty) : Option Nat :=
  match ty with
  | .prim size => size.toNat?
  | .const _ (.num mantissa exponent) =>
    if mantissa < 0 || exponent != 0 then none else some mantissa.toNat
  | .const (.prim size) _ => none
  | _ => none

def fixedArray (ty : Ty) : Option (Ty × Nat) := do
  let element ← fixedArrayElement ty
  let .app (.app (.prim "fixedArray") _) size := ty | none
  return (element,← arrayLength size)
def tupleTy (items : List Ty) := items.foldl Ty.app (.prim "tuple")
def plainSlot (key : String) := !key.contains '.' && !key.startsWith "$"
def Pattern.validNames : Pattern → Bool
  | .bind key => plainSlot key
  | .tag _ ps | .tuple ps => ps.all Pattern.validNames
  | _ => true
def argumentTy (params : List Slot) := Ty.args (params.map fun s => ⟨s.key,s.ty,s.mode⟩)
def specializeFuel (types : List (String × Ty)) : Nat → Ty → Ty
  | 0, _ => .prim "unit"
  | fuel+1, ty => match ty with
    | .var k => (types.lookup k).getD (.var k)
    | .app h t => .app (specializeFuel types fuel h) (specializeFuel types fuel t)
    | .args slots => .args (slots.map fun slot => ⟨slot.key,specializeFuel types fuel slot.ty,slot.mode⟩)
    | .assoc source iface name => .assoc (specializeFuel types fuel source) iface name
    | .fn params result escaping => .fn (params.map fun (ty,mode) => (specializeFuel types fuel ty,mode))
        (specializeFuel types fuel result) escaping
    | t => t

def specialize (types : List (String × Ty)) (ty : Ty) : Ty := specializeFuel types typeBudget ty

def genericsOf (d : Decl) := d.generics.map Generic.name

/-- 按类型实参代入声明的接口。 -/
def Decl.instanceWith (d : Decl) (subst : List (String × Ty)) : Decl := Id.run do
  let sub := specialize subst
  return {d with api := {d.api with result := sub d.api.result, params := d.api.params.map fun s => {s with ty := sub s.ty}}}

def Decl.instanceFor (d : Decl) (p : Plan) : Decl := d.instanceWith ((genericsOf d).zip p.types)
def literalFits (ty : Ty) (v : Json) : Bool := match ty with
  | .prim "unit" => v == .null
  | .prim "bool" => v.getBool?.isOk
  | .prim "text" => v.getStr?.isOk
  | .prim "entity" => v.getNat?.isOk
  | _ => (numericLiteral ty v).isOk

def expectedTick : Op → Option Tick
  | .apply _ => some .call | .callFn => some .call | .next _ => some .next | .loop => some .back
  | .spawn => some .spawn | .start _ => some .start | _ => none

def coversAll : Pattern → Bool | .any | .bind _ => true | _ => false

def tupleFields : Ty → Option (List Ty)
  | .prim "tuple" => some []
  | .app head field => (tupleFields head).map (· ++ [field])
  | _ => none

def patternSlots (ds : List Decl) : Nat → Pattern → Ty → Check (List Slot)
  | 0, _, _ => throw "模式深度错误"
  | fuel+1, pat, ty => do
    let group := fun (patterns : List Pattern) (types : List Ty) => do
      require (patterns.length == types.length) "模式的分量数不符"
      let slots := (← (patterns.zip types).mapM fun (item,expected) => patternSlots ds fuel item expected).flatten
      require (distinct (slots.map Slot.key)) "模式重复绑定"
      return slots
    match pat with
    | .any => return []
    | .bind name => return [⟨name,ty,.val,none⟩]
    | .tuple items => group items (← need (tupleFields ty) "元组模式类型不符")
    | .literal value =>
      let optionalNone := match ty with | .app (.prim "optional") _ => value == .null | _ => false
      require (optionalNone || literalFits ty value) "字面量模式类型不符"
      return []
    | .tag name items =>
      let .named id := ty | throw "变体模式类型不符"
      let decl ← lookup ds id
      require (decl.kind == .variant) "变体模式需要枚举"
      let member ← need (decl.members.find? (·.name == name)) "找不到模式变体"
      group items (if member.ty == unitTy then [] else if items.length == 1 then [member.ty] else (tupleFields member.ty).getD [member.ty])

def irrefutable : Nat → Pattern → Bool
  | 0, _ => false
  | fuel+1, .tuple items => items.all (irrefutable fuel)
  | _+1, pat => coversAll pat

def coverage (ds : List Decl) (ty : Ty) (patterns : List Pattern) : Bool :=
  patterns.any (fun pat => irrefutable ((toJson pat).compress.length+1) pat) || (match ty with
    | .named id => (lookup ds id).toOption.any fun d => d.kind == .variant && d.members.all (fun m => m.fallbackTree.isSome || m.fallback.isSome || patterns.any fun pat =>
        match pat with | .tag k ps => k == m.name && (patternSlots ds ((toJson pat).compress.length+1) pat ty).isOk && ps.all coversAll | _ => false)
    | .prim "bool" => patterns.contains (.literal (toJson true)) && patterns.contains (.literal (toJson false))
    | _ => false)

def completePlan (params : List Slot) (plan : Plan) : Check (List (String × Origin)) := do
  let keys := plan.slots.map Prod.fst
  require (keys == (params.map Slot.key).filter keys.contains) "调用计划的参数身份或顺序不符"
  params.mapM fun slot => do
    if let some origin := plan.slots.lookup slot.key then return (slot.key,origin)
    require slot.defaultRoot.isSome "新增参数没有默认值"
    return (slot.key,.defaultValue)

/-- 装载期已知的实现规则表。 -/
def rulesOf (ds : List Decl) : List Rule := ds.filterMap fun d =>
  d.impl.map fun impl => ⟨d.id,d.generics,impl⟩

/-- 把调用计划的静态目标解析成声明及其类型实参。直接目标的实参写在计划里；
接口方法按（接口，具体类型）选出实现后，实参就是实现的泛型形参到匹配结果的对应。
`types` 把调用方声明的类型形参代进去；`assumptions` 是这些形参上已经成立的约束。 -/
def resolveTargetWith (ds : List Decl) (p : Plan) (types : List (String × Ty) := [])
    (assumptions : List Proof := []) : Check (Decl × List (String × Ty)) := do
  match p.target with
  | .decl id =>
    let d ← lookup ds id
    return (d,(genericsOf d).zip p.types)
  | .method iface name selfTy => do
    let selfTy := specialize types selfTy
    -- 接取者还是类型变量、而它上的约束已知时，方法签名就是接口里那个（`Self` 换成该变量），
    -- 不做实例选择：选哪个实现要到具体类型上才知道（规范 85–86 行）。
    if selfTy.hasVar && assumptions.contains (iface,selfTy) then
      let owner ← lookup ds iface
      let member ← need (owner.members.find? (·.name == name)) ("找不到接口方法 `" ++ name ++ "`")
      let api ← need member.api "接口成员没有方法签名"
      let sub := specialize [("Self",selfTy)]
      let signature : Interface :=
        { api with result := sub api.result
                   params := api.params.map fun slot => { slot with ty := sub slot.ty } }
      let signatureDecl : Decl := { id := iface, kind := .function, api := signature }
      return (signatureDecl,[])
    let (rule,bindings) ← selectImpl (rulesOf ds) iface selfTy assumptions
    let id ← need (rule.impl.methods.lookup name) ("找不到接口方法 `" ++ name ++ "`")
    let d ← lookup ds id
    -- 实现的泛型形参按匹配结果代入；没被匹配到的保留成类型变量。
    let subst := d.generics.map fun g => (Generic.name g,(bindings.lookup (Generic.name g)).getD (.var (Generic.name g)))
    return (d,subst)

def resolveTarget (ds : List Decl) (p : Plan) (types : List (String × Ty) := [])
    (assumptions : List Proof := []) : Check Decl :=
  return (← resolveTargetWith ds p types assumptions).1

/-- 调用计划的目标声明（先按 `types` 代入调用方泛型，再做接口选择）。 -/
def resolveInstance (ds : List Decl) (p : Plan) (types : List (String × Ty) := [])
    (assumptions : List Proof := []) : Check Decl := resolveTarget ds p types assumptions
def checkPlan (ds : List Decl) (p : Plan) (args : List Node) (types : List (String × Ty) := [])
    (assumptions : List Proof := []) : Check Decl := do
  let (d,subst) ← resolveTargetWith ds p types assumptions
  -- 直接目标要求类型实参个数与声明一致；接口方法的实参来自实现匹配，不写在计划里。
  if p.target.isDecl then require (p.types.length == d.generics.length) "generic arity"
  let d := d.instanceWith subst
  let slots ← completePlan d.api.params p
  let mut used := []
  for (slot, (_, origin)) in d.api.params.zip slots do
    let index ← match origin with
    | .defaultValue => require slot.defaultRoot.isSome "missing default"; pure none
    | .receiver => require p.receiver "missing receiver"; pure (some 0)
    | .arg i => pure (some (i + (if p.receiver then 1 else 0)))
    if let some i := index then
      let arg ← need args[i]? "argument index"
      require ((arg.ty == slot.ty || unfoldAssoc assumptions ds arg.ty == slot.ty) &&
        (match slot.mode with | .val => arg.access == .value | .ref => arg.access != .value | .inout => arg.access == .write | .own => match arg.op with | .localPos _ => true | _ => false)) "argument type/mode"
      used := i :: used
  require (distinct used && used.length == args.length) "arguments not used exactly once"
  return d

def edgeBindings (ds : List Decl) (nodes : List Node) (storage : Bool) (node : Node) (index : Nat) : List Slot := Id.run do
  match node.op with
  | .matchOn patterns =>
    if index == 0 then return []
    let some pat := patterns[index-1]? | return []
    let some subject := node.edges.head? >>= (fun e => nodes.find? (·.key == e.child)) | return []
    return (patternSlots ds ((toJson pat).compress.length+1) pat subject.ty).toOption.getD []
  | .bind slot => return if index == 1 then [if storage then {slot with mode := .own} else slot] else []
  | .alias slot => return if index == 1 then [if storage then {slot with mode := .ref} else slot] else []
  | .advanceRow _ slots => return if index == 1 then slots else []
  | .conditions checks =>
    if index > checks.length then return []
    let mut bound := []
    for (check,part) in (checks.take index).zipIdx do
      match check with
      | .test => pure ()
      | .probe slot => bound := slot :: bound
      | .present pat =>
        if let some edge := node.edges[part]? then
          if let some child := nodes.find? (·.key == edge.child) then
            if let .app (.prim "optional") ty := child.ty then
              bound := ((patternSlots ds ((toJson pat).compress.length+1) pat ty).toOption.getD []) ++ bound
    return bound
  | _ => return []

abbrev ScopeTable := List (String × List Slot)

def spreadScopes (ds : List Decl) (nodes : List Node) (storage : Bool) (roots : ScopeTable) : ScopeTable :=
  nodes.reverse.foldl (fun table node =>
    let env := (table.lookup node.key).getD []
    node.edges.zipIdx.foldl (fun acc (edge,index) =>
      (edge.child,edgeBindings ds nodes storage node index ++ env) :: acc) table) roots

def defaultScopes (earlier : List Slot) (roots : ScopeTable) : List Slot → ScopeTable
  | [] => roots
  | slot :: rest => defaultScopes (slot :: earlier)
      (match slot.defaultRoot with | some key => (key,earlier) :: roots | none => roots) rest

def forestScopes (api : Interface) (nodes : List Node) (main : Option String) (storage := false) (ds : List Decl := []) : ScopeTable :=
  spreadScopes ds nodes storage (defaultScopes [] (main.toList.map fun key => (key,api.params ++ api.captures)) api.params)

def scopes (api : Interface) (b : Body) := forestScopes api b.nodes b.root

def resolveSlots (scope : List Slot) : List String → Check (List Slot)
  | [] => pure []
  | key :: rest => do
    let slot ← need (scope.find? (·.key == key)) "operand/result mismatch"
    return slot :: (← resolveSlots scope rest)

def nodeBindings (params scope : List Slot) : Op → Check (List Slot)
  | .local key | .localPos key => resolveSlots scope [key]
  | .next keys => resolveSlots params keys
  | .constParam _ => pure []
  | _ => pure []

def checkBoundNode (ds : List Decl) (result : Ty) (bindings : List Slot) (patch : Bool) (n : Node) (kids : List Node) (domain : Domain) (types : List (String × Ty) := []) (assumptions : List Proof := []) : Check Unit := do
  let ts := kids.map Node.ty
  -- 关联类型投影归一后再比类型。声明层只把能定下来的投影展开：泛型实现
  -- `impl<T: Head> Head for [T] { type Item = T.Item }` 让 `[T].Item` 与 `T.Item`
  -- 是同一种类型，而结点类型两种写法都可能出现（`fauxc run` 不复查制品类型，
  -- 装载时也不该因为这个拒绝）。
  let rules := rulesOf ds
  let normalize := fun (ty : Ty) => projectTypeKeep rules assumptions ty
  let equalTy := fun (left right : Ty) => left == right || normalize left == normalize right
  let same := fun (ins : List Ty) (out : Ty) =>
    ins.length == ts.length && (ins.zip ts).all (fun (expected,actual) => equalTy expected actual) && equalTy n.ty out
  require (n.tick == expectedTick n.op) "fuel annotation"
  require (n.access == (match n.op with
    | .resource _ | .component _ => if domain == .view then .read else .write
    | .localPos _ => if bindings.head?.any (fun s => [.inout,.own].contains s.mode) then .write else .read
    | .field _ | .index | .inside => (kids.head?.map Node.access).getD .value | _ => .value)) "access"
  for (e,c) in n.edges.zip kids do
    let mode := match n.op with
      | .arguments plan => Id.run do
        let idx := n.edges.idxOf e
        let origin := if plan.receiver && idx == 0 then Origin.receiver else .arg (idx - (if plan.receiver then 1 else 0))
        return ((resolveTargetWith ds plan types assumptions).toOption.bind fun (d,_) => ((plan.slots.find? (·.2 == origin)).bind fun item => (d.api.params.find? (·.key == item.1)).map Slot.mode))
      | .next _ => bindings[n.edges.idxOf e]?.map Slot.mode
      | _ => none
    let moving := n.op == .load && e.use == .consume && n.ty == c.ty && c.access != .value
    require (e.use == (if mode == some .own || moving then .consume else if c.access == .value then .read else if n.op == .load && n.ty == optionTy c.ty then .probe else .forward)) "operand use"
  let ok ← match n.op with
  | .lit v => pure (kids.isEmpty && literalFits n.ty v)
  | .local _ | .localPos _ => pure (kids.isEmpty && bindings.head?.any (·.ty == n.ty))
  | .bind slot | .alias slot => pure (plainSlot slot.key && same [slot.ty,n.ty] n.ty && kids[1]?.any (·.access == .value) &&
      kids.head?.any (fun k => if n.op == .bind slot then k.access == .value else k.access != .value && (slot.mode != .inout || k.access == .write)))
  | .resource id => do let d ← lookup ds id; pure (d.kind == .resource && same [] d.api.result)
  | .field name => do
    let some (.named id) := ts.head? | throw "not a record position"
    let d ← lookup ds id
    pure (kids.length == 1 && n.access != .value && d.members.any fun m => m.name == name && m.ty == n.ty)
  | .index => pure (n.access != .value && kids[1]?.any (·.access == .value) && (same [arrayTy n.ty,intTy] n.ty ||
      ts.head?.any (fun base => (fixedArrayElement base).any fun element => same [base,intTy] element) ||
      ts[1]?.any (fun key => same [.app (.app (.prim "map") key) n.ty,key] n.ty) ||
      ts[1]?.any (fun key => same [.app (.app (.prim "orderedMap") key) n.ty,key] n.ty)))
  | .inside => pure (n.access != .value && same [optionTy n.ty] n.ty)
  | .spawn => pure (same [] (.prim "entity"))
  | .query required => do
    for id in required do require ((← lookup ds id).kind == .component) "query requires component"
    pure (distinct required && same [] (.prim "cursor"))
  | .advance => pure (same [.prim "cursor"] (optionTy (.prim "entity")))
  | .openCursor source => do
    let operands ← match source with
      | .registry id => pure ((← lookup ds id).kind == .registry && ts.isEmpty)
      | .inputs id => pure ([Kind.record,.variant].contains (← lookup ds id).kind && ts.isEmpty)
      | .sequence => pure (match ts with
        | [.app (.prim "array") _] | [.app (.prim "set") _]
        | [.app (.app (.prim "map") _) _] | [.app (.app (.prim "orderedMap") _) _] => true
        | [ty] => (fixedArrayElement ty).isSome
        | _ => false)
      | .rows terms _ =>
        let kinds ← terms.mapM fun (id,_) => return (← lookup ds id).kind
        pure (ts.isEmpty && distinct (terms.map Prod.fst) && kinds.all (· == .component))
    pure (operands && n.ty == .prim "cursor")
  | .advanceRow pat slots => pure (same [.prim "cursor",unitTy,unitTy] unitTy && distinct (slots.map Slot.key) &&
      slots.all (fun s => plainSlot s.key) && pat.validNames)
  | .conditions checks => do
    let valid ← (checks.zip kids).allM fun (condition,kid) => do
      match condition with
      | .test => pure (kid.ty == boolTy && kid.access == .value)
      | .probe slot => pure (plainSlot slot.key && slot.ty == kid.ty && kid.access != .value &&
          (slot.mode == .ref || (slot.mode == .inout && kid.access == .write)))
      | .present pat =>
        require pat.validNames "模式绑定槽身份不合法"
        let .app (.prim "optional") element := kid.ty | return false
        let _ ← patternSlots ds ((toJson pat).compress.length+1) pat element
        pure (kid.access == .value)
    pure (valid && kids.length == checks.length+2 && (ts.drop checks.length) == [n.ty,n.ty])
  | .convert => pure ((ts == [intTy] && n.ty == boolTy) || (ts == [boolTy] && n.ty == intTy) || ts == [n.ty] || (ts.length == 1 && ts.all isNumeric && isNumeric n.ty))
  | .insert => pure (match kids with
    | [table,key,v] => table.ty == .app (.app (.prim "map") key.ty) v.ty && table.access == .write && key.access == .value && v.access == .value && n.ty == unitTy | _ => false)
  | .insertKey => pure (match kids with
    | [table,key,v] => (match table.ty with
        | .app (.app (.prim "map") kt) vt | .app (.app (.prim "orderedMap") kt) vt => kt == key.ty && vt == v.ty
        | _ => false) && table.access == .write && key.access == .value && v.access == .value && n.ty == boolTy
    | _ => false)
  | .destroy => pure (same [.prim "entity"] unitTy)
  | .component id | .install id | .remove id => do
    let d ← lookup ds id
    pure (d.kind == .component && (match n.op with
      | .install _ => same [.prim "entity",.named id] unitTy
      | .remove _ => same [.prim "entity"] unitTy | _ => same [.prim "entity"] (.named id)))
  | .load => pure (kids.length == 1 && kids.head?.any (fun c => c.access != .value && (c.ty == n.ty || optionTy c.ty == n.ty)))
  | .store => pure (match ts with
    | [stored,value] => equalTy stored value && n.ty == unitTy && kids.head?.any (·.access == .write)
    | _ => false)
  | .binary op => pure (match ts with | [left,right] => numericSignature op left right n.ty | _ => false)
  | .branch => pure (same [boolTy,n.ty,n.ty] n.ty)
  | .block => pure (equalTy n.ty (ts.getLast?.getD unitTy))
  | .mark label => pure (same [n.ty] n.ty && n.key == label)
  | .next names => pure (patch && distinct names && names.length == kids.length && n.ty == result &&
      (bindings.zip kids).all fun (s,arg) => s.ty == arg.ty &&
        (match s.mode with | .val => arg.access == .value | .ref => arg.access != .value | .inout => arg.access == .write | .own => match arg.op with | .localPos _ => true | _ => false))
  | .ret => pure (same [result] result)
  | .yield => pure (same [] unitTy)
  | .loop => pure (same [unitTy] unitTy)
  | .brk _ | .cont _ => pure (same [] unitTy)
  | .emit => pure (kids.length == 1 && n.ty == unitTy && (ts.head?.any fun t => match t with | .named _ => true | _ => false))
  | .events id => do let _ ← lookup ds id; pure (same [] (arrayTy (.named id)))
  | .inputs => pure (same [] (arrayTy (.prim "input")))
  | .constant id => do let d ← lookup ds id; pure (d.kind == .constant && same [] d.api.result)
  | .registryGet id => do let d ← lookup ds id; pure (d.kind == .registry && same [.prim "text"] d.api.result)
  | .construct "record" names => do
    let .named id := n.ty | throw "record type"
    let d ← lookup ds id
    pure ([Kind.record,.uniqueRecord,.resource,.component].contains d.kind && distinct names && names.length == ts.length &&
      (names.zip ts).all (fun (k,t) => d.members.any (fun m => m.name == k && m.ty == t)) &&
      d.members.all (fun m => names.contains m.name || m.initial.isSome))
  | .construct "tuple" [] => pure (n.ty == tupleTy ts)
  | .construct "array" [] => pure (match n.ty with
    | .app (.prim "array") t => ts.all (· == t)
    | _ => (fixedArray n.ty).any fun (t,size) => ts.length == size && ts.all (· == t))
  | .construct "map" [] => pure (match n.ty with
    | .app (.app (.prim "map") key) value | .app (.app (.prim "orderedMap") key) value =>
      ts == (List.replicate (ts.length/2) [key,value]).flatten
    | _ => false)
  | .construct "none" [] => pure (match n.ty with | .app (.prim "optional") _ => ts.isEmpty | _ => false)
  | .lift => pure (ts.length == 1 && ts.head?.any (fun t => n.ty == optionTy t))
  | .arguments plan => do let d ← checkPlan ds plan kids types assumptions; pure (n.ty == argumentTy d.api.params)
  | .apply plan | .start plan | .schedule plan => do
    let d := (← resolveTargetWith ds plan types assumptions).1.instanceWith
      (← resolveTargetWith ds plan types assumptions).2
    let kindOk := match n.op with | .start _ => d.kind == .task | .schedule _ => d.kind == .action | _ => d.kind == .function
    let arg := kids.getLast?
    -- 结果类型可能写成 `T.Item`，而被调声明里的签名是 `[T].Item`。
    -- 在声明层面只能把能定下来的投影展开，展不开的保留原样再比。
    let rules := rulesOf ds
    let result := projectTypeKeep rules assumptions d.api.result
    let accepted := ts == [argumentTy d.api.params] &&
      (n.ty == d.api.result || n.ty == result ||
        projectTypeKeep rules assumptions n.ty == result ||
        unfoldAssoc assumptions ds n.ty == unfoldAssoc assumptions ds result)
    pure (kindOk && arg.any (·.op == .arguments plan) &&
      (match n.op with
        | .apply _ => accepted
        | .start _ => same [argumentTy d.api.params] unitTy
        | _ => same [intTy,argumentTy d.api.params] unitTy))
  | .construct "variant" [tag] => do
    let .named id := n.ty | throw "variant type"
    let d ← lookup ds id
    pure (d.kind == .variant && d.members.any fun m => m.name == tag &&
      (ts == (if m.ty == unitTy then [] else [m.ty]) || (tupleFields m.ty).any (· == ts)))
  | .matchOn ps => do
    let subject ← need ts.head? "匹配缺少被匹配值"
    for pat in ps do
      require pat.validNames "模式绑定槽身份不合法"
      let _ ← patternSlots ds ((toJson pat).compress.length+1) pat subject
    pure (kids.length == ps.length+2 && kids.tail.all (·.ty == n.ty) && kids.getLast?.any (·.op == .miss) &&
      coverage ds subject ps && distinct ps && !ps.dropLast.any (fun pat => irrefutable ((toJson pat).compress.length+1) pat))
  | .miss => pure kids.isEmpty
  | .register id _ => do let d ← lookup ds id; pure (d.kind == .registry && same [d.api.result] unitTy)
  | .registerValue id => do let d ← lookup ds id; pure (d.kind == .registry && same [.prim "text",d.api.result] (entryTy id))
  | .entryId id _ => do let d ← lookup ds id; pure (d.kind == .registry && same [] (entryTy id))
  | .entryName => pure (match ts with | [.app (.prim "Id") (.named _)] => n.ty == .prim "text" | _ => false)
  | .snapshot => pure (same [] (.named (Id.named "std.shell" "WorldSnapshot")))
  | .makeFn target => do
    let d ← lookup ds target
    let .fn params result _ := n.ty | throw "函数值类型不符"
    -- 捕获按顺序给出；函数类型的形参与结果必须和目标声明一致。
    pure (kids.length == d.api.captures.length && d.api.result == result &&
      d.api.params.map (·.ty) == params.map Prod.fst)
  | .callFn => do
    let some (.fn params result _) := ts.head? | throw "函数值类型不符"
    -- 实参按函数类型里的方式传：值参数要值，位置参数要位置。
    let passing : Bool := (kids.drop 1).zip params |>.all fun (kid,param) =>
      kid.ty == param.1 &&
        (match param.2 with
          | .val => kid.access == .value
          | .ref => kid.access != .value
          | .inout => kid.access == .write
          | .own => match kid.op with | .localPos _ => true | _ => false)
    pure (kids.length == params.length + 1 && n.ty == result && passing)
  | .constParam name =>
    -- 常量形参不在局部作用域里，而在声明的类型实参里：按已代入的常量类型校验。
    let some constant := types.lookup name | throw "常量形参不在作用域"
    let base := match constant with | .const base _ => base | _ => constant
    pure (kids.isEmpty && n.ty == base)
  | .withScope _ | .deferScope _ => pure (same [n.ty,unitTy] n.ty)
  | _ => throw ("unsupported instruction " ++ (toJson n.op).compress)
  unless (match n.op with | .load | .store | .insert | .insertKey | .field _ | .index | .inside | .alias _ | .arguments _ | .next _ | .callFn | .openCursor .sequence | .conditions _ => true | _ => false) do
    require (kids.all (·.access == .value)) "position used as value"
  if n.op == .store then require (kids[1]?.any (·.access == .value)) "storing position"
  if n.op == .insertKey then require (kids[1]?.any (·.access == .value)) "inserting a position"
  require ok "operand/result mismatch"

def checkNode (ds : List Decl) (api : Interface) (scope : List Slot) (patch : Bool) (n : Node) (kids : List Node) (domain : Domain)
    (types : List (String × Ty) := []) (assumptions : List Proof := []) : Check Unit := do
  checkBoundNode ds api.result (← nodeBindings api.params scope n.op) patch n kids domain types assumptions

def checkForestWith (id : Id) (result : Ty) (defaults : List (String × Ty))
    (nodes : List Node) (main : Option String) (check : Node → List Node → Check Unit)
    (owned : String → String → Check Slot) (ds : List Decl := [])
    (assumptions : List Proof := []) : Check Unit := do
  let mut seen : List Node := []
  let mut used : List String := []
  let getNode := fun key => need (nodes.find? (·.key == key)) ("找不到节点：" ++ key)
  for n in nodes do
    let atNode := id.label ++ "/" ++ n.key ++ ": "
    require (!n.key.isEmpty && n.key != "$entry" && !seen.any (·.key == n.key) && n.site.pkg == id.pkg) (atNode ++ "identity/source")
    let kids ← n.edges.mapM fun e => need (seen.find? (·.key == e.child)) (atNode ++ "missing earlier child " ++ e.child)
    (check n kids).mapError (atNode ++ ·)
    seen := n :: seen
    used := n.edges.map Edge.child ++ used
  if let some key := main then
    let root ← getNode key
    -- 根的类型可能写成与声明结果不同形式的关联类型投影；展开后比。
    require ((root.ty == result || unfoldAssoc assumptions ds root.ty == unfoldAssoc assumptions ds result) &&
      root.access == .value) (id.label ++ ": root result")
  let roots := main.toList ++ defaults.map Prod.fst
  require (distinct (roots ++ used) && roots.length + used.length == seen.length && roots.all (fun k => seen.any (·.key == k))) "not a tree/default forest"
  for (key,ty) in defaults do
    let node ← getNode key
    require (node.ty == ty && node.access == .value) "默认值的类型或权限不符"
  let mut depths : List (String × Nat) := []
  let mut moved : List String := []
  for n in nodes do
    match n.op with
    | .local k | .localPos k => require (!moved.contains k) (id.label ++ "/" ++ n.key ++ ": use after move")
    | _ => pure ()
    for edge in n.edges do
      if edge.use == .consume then
        let source ← getNode edge.child
        let .localPos k := source.op | throw "move requires slot"
        let slot ← owned n.key k
        require (slot.mode == .own && !k.startsWith "host." && !moved.contains k) "not owned or already moved"
        moved := k::moved
  for n in nodes.reverse do
    let enclosing := (depths.lookup n.key).getD 0
    match n.op with
    | .brk k | .cont k => require (k < enclosing) (id.label ++ "/" ++ n.key ++ ": not in loop")
    | _ => pure ()
    if enclosing != 0 then require (!n.edges.any (·.use == .consume)) "move inside loop"
    for e in n.edges do depths := (e.child,enclosing + (if n.op == .loop then 1 else 0))::depths
    if n.op == .miss then require (nodes.any fun parent => match parent.op with
      | .matchOn _ => parent.edges.getLast?.any (·.child == n.key) | _ => false) "orphan match miss"

def checkForest (ds : List Decl) (id : Id) (api : Interface) (patch : Bool) (nodes : List Node) (main : Option String) (domain : Domain)
    (types : List (String × Ty) := []) (assumptions : List Proof := []) : Check Unit :=
  let contexts := forestScopes api nodes main false ds
  let ownership := forestScopes api nodes main true ds
  checkForestWith id api.result (api.params.filterMap fun slot => slot.defaultRoot.map (·,slot.ty)) nodes main
    (fun node kids => checkNode ds api ((contexts.lookup node.key).getD []) patch node kids domain types assumptions)
    (fun node key => need (((ownership.lookup node).getD []).find? (·.key == key)) "move out of scope")
    ds assumptions

structure Saved where
  point : Anchor
  slots : List Slot
  parents : List (String × List Edge)
  places : List String
  cursors : List String
  owned : List String
  layerStack : Bool
  meteringOwner : Bool := true
  deriving ToJson

def saves (id : Id) (api : Interface) (b : Body) : List Saved := Id.run do
  let mut paths : List (String × List (String × List Edge)) := []
  let scopeTable := scopes api b
  let mut out := []
  for n in b.nodes.reverse do
    let path := (paths.lookup n.key).getD []
    if n.op == .yield || n.tick == some .call || n.tick == some .next then
      let slots := (scopeTable.lookup n.key).getD []
      let operands := path.flatMap (fun entry => entry.2.filterMap (fun e => (b.get e.child).toOption))
      let places := (slots.filter (fun s => [.ref,.inout].contains s.mode)).map Slot.key ++ (operands.filter (·.access != .value)).map Node.key
      let cursors := (slots.filter (·.ty == .prim "cursor")).map Slot.key ++ (operands.filter (·.ty == .prim "cursor")).map Node.key
      out := ⟨⟨id,n.key⟩,slots,path,places,cursors,(slots.filter (·.mode == .own)).map Slot.key,true,true⟩ :: out
    let mut prev := []
    for (edge,i) in n.edges.zipIdx do
      let live := match n.op with
        | .branch | .block => []
        | .matchOn _ => if i == 0 then [] else n.edges.take 1
        | _ => prev.reverse
      paths := (edge.child,(n.key,live)::path) :: paths
      prev := edge :: prev
  return out

structure Program where
  host : String
  mods : List String
  ds : List Decl
  regions : List (Anchor × Woven)
  domains : List (String × Domain)

def topo [BEq κ] (key : α → κ) (after : α → List κ) (xs : List α) : Check (List α) := do
  let mut left := xs
  let mut done_ := []
  for _ in xs do
    let x ← need (left.find? fun item => (after item).all fun k => done_.any (fun y => key y == k)) "order cycle or missing predecessor"
    left := left.filter (fun y => key x != key y)
    done_ := done_ ++ [x]
  return done_

def anchorNodeApi (ds : List Decl) (node : Node) (captures : List Slot)
    (types : List (String × Ty) := []) (assumptions : List Proof := []) : Check Interface := do
  require (node.access == .value) "cannot patch a position"
  if let .apply plan := node.op then
    return {((← resolveTarget ds plan types assumptions).instanceFor plan).api with captures}
  return {result := node.ty,captures}

/-- 锚点的接口。`types`/`assumptions` 让泛型方法体里的接口方法调用能按已成立的约束解析；
调用方没给时，按锚点所在声明自己的泛型形参在符号层面展开，并把形参上的约束当作已知事实
（规范 85–86 行：受约束的类型形参上，方法目标按接口签名解析，不做实例选择）。 -/
def anchorApi (ds : List Decl) (a : Anchor) (types : List (String × Ty) := [])
    (assumptions : List Proof := []) : Check Interface := do
  let d ← lookup ds a.decl
  if a.key == "$entry" then
    require (d.body.isSome || d.kind == .function || d.kind == .constant) "目标没有入口"
    return {d.api with captures := d.api.params}
  -- 调用方没给类型实参时按声明自己的泛型形参在符号层面展开：类型形参保留成 `var`，
  -- 常量形参换成它声明类型的常量（与 `checkDeclBody` 用的 `genericSubstitution` 一致）。
  let types :=
    if types.isEmpty then
      d.generics.map fun g => match g with
        | .type name _ => (name,.var name)
        | .const name ty => (name,.const ty (.num 0 0))
    else types
  let assumptions := assumptions ++ d.generics.flatMap fun g =>
    g.bounds.map fun iface => (iface,.var (Generic.name g))
  let (n,contexts) ← if let some node := d.defaultNodes.find? (·.key == a.key) then
    pure (node,forestScopes d.api d.defaultNodes none false ds)
  else do
    let body ← need d.body "目标没有节点表"
    pure (← body.get a.key,forestScopes d.api body.nodes body.root false ds)
  anchorNodeApi ds n ((contexts.lookup a.key).getD []) types assumptions

def windowSlots (slots : List Slot) := slots.map fun slot => {slot with defaultRoot := none}

def Patch.bodyApi (p : Patch) : Interface :=
  let params := windowSlots p.api.params
  let captures := p.api.captures.map fun s => {s with key := "host." ++ s.key, defaultRoot := none}
  let result := match p.advice with | .before | .after => unitTy | _ => p.api.result
  let captured := match p.advice with | .map => ⟨"$result",p.api.result,.val,none⟩ :: captures | _ => captures
  ⟨params,result,captured⟩

def Patch.wovenLayer (patch : Patch) (target : Interface) : Patch :=
  {patch with api.params := target.params}

def checkLayerBody (declarations : List Decl) (domains : List (String × Domain)) (patch : Patch) : Check Unit := do
  if let some body := patch.body then
    checkForest declarations patch.id patch.bodyApi true body.nodes body.root
      (← need (domains.lookup patch.id.pkg) "缺少补丁域")
  else
    require (match patch.advice with
      | .add raw | .scale raw | .atLeast raw | .atMost raw => adjustmentLiteral patch.api.result raw
      | _ => false) "missing patch body"

def captureFits (visible used : Slot) := visible.key == used.key && visible.ty == used.ty && used.mode != .own &&
  (used.mode != .inout || visible.mode == .inout)

def inferRevision (prior later : Artifact) : Check Revision := do
  require (prior.pkg == later.pkg && prior.base != later.base) "身份账需要同一本体的两个不同版本"
  let mut declarations := []
  let mut anchors := []
  for old in prior.decls do
    if let some fresh := later.decls.find? (fun item => item.id == old.id && item.kind == old.kind) then
      declarations := old.id :: declarations
      if let some body := old.body then
        if let some next := fresh.body then
          anchors := ⟨old.id,"$entry"⟩ :: anchors
          for node in body.nodes do
            let named := match node.op with | .mark label => next.nodes.any (fun other => other.key == node.key && other.op == .mark label) | _ => false
            if body == next || named then anchors := ⟨old.id,node.key⟩ :: anchors
  return ⟨prior.base,later.base,declarations,anchors⟩

def revisionPath (ledger : List Revision) (current : String) : Nat → String → Check (List Revision)
  | 0, version => if version == current then pure [] else throw "身份账成环或缺少终点"
  | fuel+1, version => do
    if version == current then return []
    let [step] := ledger.filter (·.prior == version) | throw "format/base version mismatch：身份账缺失或分叉"
    return step :: (← revisionPath ledger current fuel step.later)

def compatibleSlot (old fresh : Slot) := old.key == fresh.key && old.mode == fresh.mode && old.ty == fresh.ty

def compatibleWindow (old fresh : List Slot) := distinct (old.map Slot.key) &&
  (windowSlots old).all (fun slot => decide ((windowSlots fresh).find? (·.key == slot.key) = some slot)) &&
  fresh.all (fun slot => plainSlot slot.key) && fresh.all (fun slot => old.any (compatibleSlot · slot) || slot.defaultRoot.isSome)

theorem compatibleWindow_newDefault {old fresh : List Slot} (accepted : compatibleWindow old fresh = true)
    (member : slot ∈ fresh) (newSlot : ∀ previous ∈ old, compatibleSlot previous slot = false) :
    ∃ key, slot.defaultRoot = some key := by
  simp only [compatibleWindow, Bool.and_eq_true, List.all_eq_true] at accepted
  have present := accepted.2 slot member
  simp only [Bool.or_eq_true, List.any_eq_true] at present
  rcases present with ⟨previous, membership, matchSlot⟩ | found
  ·
    simp [newSlot previous membership] at matchSlot
  · exact Option.isSome_iff_exists.mp found

def VariantFallback.api (tree : VariantFallback) (target : Id) : Interface :=
  {params := tree.payload.filterMap id, result := .named target}

def fallbackTrees (ds : List Decl) : List (Id × VariantFallback) :=
  ds.flatMap fun decl => decl.members.filterMap fun member => member.fallbackTree.map (decl.id, ·)

/-- 派生声明（提升出来的匿名函数）不记自己的泛型形参：它沿用所属声明的。
这里把两边对齐，实例化时才知道要带哪些类型实参。 -/
def inheritDerivedGenerics (ds : List Decl) : List Decl :=
  ds.map fun d =>
    match d.id.derived with
    | [] => d
    | _ =>
      let owner := d.id.parent
      match ds.find? (fun o => o.id == owner) with
      | some o => {d with generics := o.generics}
      | none => d

def linkShapes (as : List Artifact) : Check Program := do
  let host ← need as.head? "missing base artifact"
  let mut ds := inheritDerivedGenerics (as.flatMap Artifact.decls)
  let ps := as.flatMap Artifact.patches
  require (distinct (as.map Artifact.pkg) && distinct (ds.map Decl.id ++ ps.map Patch.id)) "duplicate package/declaration"
  for a in as do
    require (a.format == 1) "format/base version mismatch"
    let ledger := host.lineage.getD []
    for step in ← revisionPath ledger host.base ledger.length a.base do
      for use in a.imports.filter (·.target.pkg == host.pkg) do
        require (step.declarations.contains use.target) ("旧声明身份未保留：" ++ use.target.label)
        if let some key := use.anchor then
          require (step.anchors.contains ⟨use.target,key⟩) ("旧节点身份未保留：" ++ use.target.label ++ "/" ++ key)
    require (a.decls.all (·.id.pkg == a.pkg) && a.patches.all (·.id.pkg == a.pkg)) "foreign declaration owner"
    for ext in a.extensions do
      let d ← lookup ds ext.target
      require ([Kind.variant,.record,.uniqueRecord,.component,.resource].contains d.kind) "not extensible"
      require (distinct ((d.members ++ ext.members).map Member.name)) "duplicate member"
      for m in ext.members do
        if d.kind == .variant then
          if let some tree := m.fallbackTree then
            require (tree.decl.pkg == a.pkg) "回退表达式不属于扩展模块"
            let types := if m.ty == unitTy then [] else if tree.payload.length == 1 then [m.ty] else (tupleFields m.ty).getD []
            require (types.length == tree.payload.length && (types.zip tree.payload).all (fun (ty,slot) =>
              slot.all (fun s => s.ty == ty && s.mode == .val && s.defaultRoot.isNone))) "回退负载绑定不符"
            require (distinct ((tree.api d.id).params.map Slot.key)) "回退负载绑定重复"
          else require (m.fallback.any fun k => d.members.any (fun old => old.name == k && old.ty == m.ty)) "缺少兼容的回退变体"
        else require (m.initial.isSome && m.fallbackTree.isNone) "字段扩展需要初值"
      ds := ds.map fun item => if item.id == d.id then {item with members := item.members ++ ext.members} else item
  require (distinct (ds.map Decl.id ++ ps.map Patch.id ++ (fallbackTrees ds).map (·.2.decl))) "回退声明身份重复"
  for a in as do
    require (a.decls.all (fun d => d.members.all (·.fallbackTree.isNone))) "回退表达式必须由扩展声明拥有"
    for i in a.imports do
      let d ← lookup ds i.target
      let api ← i.anchor.elim (pure d.api) (fun k => anchorApi ds ⟨i.target,k⟩)
      require (d.kind == i.kind && api.result == i.api.result && i.api.params.all (fun s => api.params.any (compatibleSlot s)) &&
        i.members.all (fun m => d.members.any fun h => h.name == m.name && h.ty == m.ty) &&
        i.api.captures.all (fun used => api.captures.any (captureFits · used))) ("import shape " ++ i.target.label)
      require ((!d.effects.read || i.allowed.read) && (!d.effects.write || i.allowed.write) && (!d.effects.suspend || i.allowed.suspend)) "import effect"
  return ⟨host.pkg,(as.tail.map Artifact.pkg).filter (fun pkg => !["std.core","std.shell"].contains pkg),ds,[],as.map fun a => (a.pkg,a.domain)⟩

def checkFallbackBody (shapes : Program) (target : Id) (tree : VariantFallback) : Check Unit := do
  let domain ← need (shapes.domains.lookup tree.decl.pkg) "缺少扩展域"
  checkForest shapes.ds tree.decl (tree.api target) false tree.body.nodes tree.body.root domain
  require ((← tree.body.get tree.body.root).ty == .named target) "回退结果类型不符"

/-- 在声明自己的泛型形参上做检查时用的替换：类型形参保留成 `var`，
常量形参换成它声明类型的常量（值取 0，`constParam` 只要看到类型）。 -/
def genericSubstitution (d : Decl) : List (String × Ty) :=
  d.generics.map fun g => match g with
    | .type name _ => (name,.var name)
    | .const name ty => (name,.const ty (.num 0 0))

def checkDeclBody (ds : List Decl) (domains : List (String × Domain)) (d : Decl) : Check Unit := do
  let domain ← need (domains.lookup d.id.pkg) "缺少声明域"
  -- 校验在符号层面进行：泛型形参按 `var` 保留，但把静态约束当作已知事实，
  -- 这样泛型实现的方法体里再调用同一接口方法才是合法的。
  -- 常量形参按它声明的类型代入；`constParam` 的结果类型就是它。
  let types := genericSubstitution d
  let assumptions := d.generics.flatMap fun g => g.bounds.map fun iface => (iface,.var (Generic.name g))
  if d.defaultNodes.isEmpty && d.body.isSome then
    if let some b := d.body then checkForest ds d.id d.api false b.nodes b.root domain types assumptions
  else
    checkForest ds d.id d.api false d.defaultNodes none domain types assumptions
    if let some b := d.body then
      require (distinct ((d.defaultNodes ++ b.nodes).map Node.key)) "声明内节点身份重复"
      let api := {d.api with params := d.api.params.map fun slot => {slot with defaultRoot := none}}
      checkForest ds d.id api false b.nodes b.root domain types assumptions

def checkWeaveDecls (shapes : Program) (active : Id → Bool) : Check Unit :=
  (shapes.ds.filter (fun d => active d.id)).forM (checkDeclBody shapes.ds shapes.domains)

def checkPatch (shapes : Program) (patch : Patch) : Check Unit := do
  let target ← anchorApi shapes.ds patch.target
  require (compatibleWindow patch.api.params target.params && target.result == patch.api.result &&
    patch.api.captures.all (fun used => target.captures.any (captureFits · used))) ("patch interface " ++ patch.id.label)
  checkLayerBody shapes.ds shapes.domains patch

def checkWeaveInputs (shapes : Program) (ps : List Patch) (active : Id → Bool) : Check (List Patch) := do
  (fallbackTrees shapes.ds).forM fun (target,tree) => checkFallbackBody shapes target tree
  checkWeaveDecls shapes active
  let sorted ← topo Patch.id Patch.after ps
  sorted.forM (checkPatch shapes)
  return sorted

def weaveLayers (ds : List Decl) (anchor : Anchor) (sorted : List Patch) : Check (List Patch) :=
  (sorted.filter (·.target == anchor)).mapM fun layer => do
    return layer.wovenLayer (← anchorApi ds anchor)

def regionEntries (decl : Decl) : Check (List (String × Option Node)) := do
  let entries := decl.defaultNodes.map fun node => (node.key,some node)
  if let some body := decl.body then
    return ("$entry",some (← body.get body.root)) :: entries ++ body.nodes.map fun node => (node.key,some node)
  return if decl.kind == .function || decl.kind == .constant then ("$entry",none) :: entries else entries

def weaveRegion (ds : List Decl) (sorted : List Patch) (owner : Id) (entry : String × Option Node) : Check (Anchor × Woven) := do
  let anchor := Anchor.mk owner entry.1
  return (anchor,⟨entry.2,← weaveLayers ds anchor sorted⟩)

def weaveRegions (ds : List Decl) (sorted : List Patch) (active : Id → Bool) : Check (List (Anchor × Woven)) := do
  let groups ← (ds.filter (fun decl => active decl.id)).mapM fun decl => do
    (← regionEntries decl).mapM (weaveRegion ds sorted decl.id)
  return groups.flatten.reverse

def weaveCode (shapes : Program) (ps : List Patch) (active : Id → Bool) : Check Program := do
  let sorted ← checkWeaveInputs shapes ps active
  let regions ← weaveRegions shapes.ds sorted active
  return {shapes with regions}

def link (as : List Artifact) : Check Program := do
  weaveCode (← linkShapes as) (as.flatMap Artifact.patches) (fun _ => true)

end Faux.Core
