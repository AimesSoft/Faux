import Front.Expr
import Front.Resolve

namespace Front
open Faux.Core

private abbrev Result := Except Issue
private def err (pos : Pos) (rule msg : String) : Result α := throw ⟨pos,rule,msg⟩
private def pending (pos : Pos) (msg : String) : Result α := err pos "unsupported" msg
private def unitTy := Ty.prim "unit"
private def boolTy := Ty.prim "bool"
private def unlift : Ty → Ty
  | .app (.prim "optional") elem => elem | ty => ty

private def indexed : Ty → Option (Ty × Ty)
  | .app (.prim "array") elem | .app (.app (.prim "fixedArray") elem) _ => some (.prim "i32",elem)
  | .app (.app (.prim "map") key) elem | .app (.app (.prim "orderedMap") key) elem => some (key,elem)
  | _ => none

def tupleElements : Ty → Option (List Ty)
  | .prim "tuple" => some []
  | .app head item => return (← tupleElements head) ++ [item]
  | _ => none

structure Local where
  name : String
  ty : Ty
  writable : Bool

private def lookup := Module.lookup

private def registryKeyTy (decl : Signature) : Ty := .app (.prim "Id") (.named decl.identity)

private def requireType (pos : Pos) (ty : Ty) (want : Option Ty) : Result Ty := do
  if let some target := want then
    unless ty == target || ty == unlift target do err pos "exact-type" "值的类型与期望类型不符"
    return target
  return ty

private def intInfo (name : String) := do
  let first ← name.toList.head?
  guard (first == 'i' || first == 'u')
  let bits ← (String.ofList (name.toList.drop 1)).toNat?
  guard ([8,16,32,64].contains bits)
  return (first == 'i', bits)

def number (mod : Module) (tok : Token) (negative : Bool) (want : Option Ty) : Result Ty := do
  let raw := tok.text.replace "_" ""
  let digits := raw.toList.takeWhile fun ch => ch.isDigit || ch == '.'
  let suffix := String.ofList (raw.toList.drop digits.length)
  let magnitude := String.ofList digits
  let decimal := magnitude.contains '.'
  let some ty := (if suffix.isEmpty then none else some (.prim suffix)) <|> want.map unlift <|>
    (if !decimal then some (.prim "i32") else if mod.domain == .sim then some (.prim "fix")
     else if mod.domain == .view then some (.prim "f32") else none)
    | err tok.pos "decimal-context" "小数需要写出类型"
  let reprTy := match ty with
    | .app (.prim "Wrap") arg | .app (.prim "Sat") arg => arg | other => other
  let .prim name := reprTy | err tok.pos "exact-type" "需要数值类型"
  if let some (signed,bits) := intInfo name then
    let some n := magnitude.toNat? | err tok.pos "exact-type" "整数不接受小数"
    let maxAbs := if signed then 2^(bits-1) else 2^bits
    unless (if negative then (signed && n ≤ maxAbs) || n == 0 else n < maxAbs) do
      err tok.pos "literal-range" "整数字面量超出类型范围"
  else if name == "fix" then
    let parts := magnitude.splitOn "."
    let frac := parts[1]?.getD ""
    let den := 10^frac.length
    let some num := ((parts.headD "") ++ frac).toNat? | err tok.pos "syntax" "定点数字面量无效"
    let ticks := (num * 2^32 * 2 + den) / (2 * den)
    unless (if negative then ticks ≤ 2^63 else ticks < 2^63) do err tok.pos "literal-range" "定点字面量超出范围"
  else unless name == "f32" || name == "f64" do err tok.pos "exact-type" "需要数值类型"
  requireType tok.pos ty want

private def place (mod : Module) (locals : List Local) : Term → Result Local
  | .marked _ inner => place mod locals inner
  | .atom token => do
    let some loc := locals.find? (·.name == token.text) | err token.pos "scope" s!"找不到名字 `{token.text}`"
    return loc
  | .project (.atom root) field => do
    if root.text == "host" then
      if let some slot := locals.find? (·.name == "host." ++ field.text) then return slot
    if root.text == "world" then
      if mod.domain == .any || mod.domain == .gpu then err root.pos "domain" "此域没有世界"
      let some res := lookup mod field.text | err field.pos "scope" "找不到资源"
      unless res.kind == .resource do err field.pos "exact-type" "这里需要资源"
      return ⟨"world." ++ field.text,.named res.identity,mod.domain == .sim⟩
    let loc ← place mod locals (.atom root)
    descend loc field
  | .project base field => do descend (← place mod locals base) field
  | .index token base key => do
    let loc ← place mod locals base
    if loc.ty == .prim "entity" then
      let .atom name := key | err key.atPos "scope" "这里需要组件名称"
      let some component := lookup mod name.text | err name.pos "scope" "找不到组件"
      unless component.kind == .component do err name.pos "exact-type" "这里需要组件"
      if mod.domain == .any || mod.domain == .gpu then err token.pos "domain" "此域没有世界"
      return ⟨loc.name ++ "[" ++ name.text ++ "]",.app (.prim "optional") (.named component.identity),mod.domain == .sim⟩
    let some (_,ty) := indexed loc.ty | pending token.pos "尚未解析此下标位置"
    return {loc with ty, name := loc.name ++ "[?]"}
  | .optional token base => do
    if token.text == "?" then err token.pos "conditional-place" "位置可能不存在；应使用条件别名"
    let loc ← place mod locals base
    let .app (.prim "optional") inner := loc.ty | err token.pos "exact-type" "解包需要可选值"
    return {loc with ty := inner}
  | term => err term.atPos "exact-type" "需要位置"
where
  descend loc field := do
    let .named id := loc.ty | err field.pos "exact-type" "此类型没有字段"
    let some record := mod.lookupId id | err field.pos "scope" "找不到字段所属类型"
    let some (_,ty) := record.fields.find? (fun entry => entry.1.text == field.text) | err field.pos "scope" "找不到字段"
    return {loc with name := loc.name ++ "." ++ field.text, ty}

private def isNumber : Ty → Bool
  | .prim name => (intInfo name).isSome || ["fix","f32","f64"].contains name
  | .app (.prim "Wrap") item | .app (.prim "Sat") item => isNumber item
  | _ => false

private def sharedCollection : Ty → Bool
  | .app (.prim "array") _ | .app (.prim "set") _ | .app (.app (.prim "map") _) _ | .app (.app (.prim "orderedMap") _) _ => true
  | _ => false

private def independent (mod : Module) (locals : List Local) (term : Term) (ty : Ty) : Result Unit := do
  if sharedCollection ty && (place mod locals term).isOk then err term.atPos "collection-save" "独立保存集合需要显式复制或移交来源"

private def checkSharedWrite (mod : Module) (slot : Local) (atPos : Pos) : Result Unit := do
  let inside := fun (base path : String) => path == base || path.startsWith (base ++ ".") || path.startsWith (base ++ "[")
  if let some (_,origin) := mod.sharedSources.find? (fun (name,_) => inside name slot.name || inside slot.name name) then
    err origin "collection-loan" s!"共享的集合来源在第 {atPos.line} 行被修改"

private def isInteger : Ty → Bool
  | .prim name => (intInfo name).isSome
  | .app (.prim "Wrap") type | .app (.prim "Sat") type => isInteger type
  | _ => false

private def integerPayload : Ty → Option Ty
  | .app (.prim "Wrap") type | .app (.prim "Sat") type => some type
  | _ => none

private def unique (mod : Module) : Ty → Bool
  | .named id => (mod.lookupId id).any (·.kind == .uniqueRecord)
  | .app head arg => unique mod head || unique mod arg
  | _ => false

private def instantiate (bindings : List (String × Ty)) : Ty → Option Ty
  | .var name => bindings.lookup name
  | .app head arg => return .app (← instantiate bindings head) (← instantiate bindings arg)
  | ty => some ty

private def constrain (pos : Pos) (formal actual : Ty) (bindings : List (String × Ty)) : Result (List (String × Ty)) := do
  match formal, actual with
  | .var name, _ =>
    if let some ty := bindings.lookup name then
      unless ty == actual do err pos "exact-type" "同一泛型参数推导出不同的类型"
      return bindings
    return (name,actual) :: bindings
  | .app head arg, .app realHead realArg => constrain pos arg realArg (← constrain pos head realHead bindings)
  | _, _ => if formal == actual then return bindings else err pos "exact-type" "实参类型不能实例化此形参"

private inductive Shape where
  | any
  | tag (name : String) (children : List Shape)

private def constructors (mod : Module) (ty : Ty) : Option (List (String × List Ty)) :=
  match ty with
  | .prim "bool" => some [("true",[]),("false",[])]
  | .app (.prim "optional") inner => some [("none",[]),("some",[inner])]
  | .named id => do
    let decl ← mod.lookupId id
    guard (decl.kind == .variant)
    return decl.variants.map fun (token,types) => (token.text,types)
  | other => (tupleElements other).map fun types => [("tuple",types)]

private def patternShape (mod : Module) : Nat → MatchPattern → Ty → Result (Shape × List Local)
  | 0, pattern, _ => pending pattern.atPos "模式嵌套过深"
  | fuel+1, pattern, ty => do
    let children := fun (tag : String) (patterns : List MatchPattern) (types : List Ty) => do
      unless patterns.length == types.length do err pattern.atPos "arity" "模式的项数不符"
      let checked ← (patterns.zip types).mapM fun (item,itemTy) => patternShape mod fuel item itemTy
      let bindings := checked.flatMap Prod.snd
      unless (bindings.map Local.name).eraseDups.length == bindings.length do
        err pattern.atPos "duplicate" "同一个模式绑定了重名变量"
      pure (Shape.tag tag (checked.map Prod.fst), bindings)
    match pattern with
    | .atom tok =>
      if tok.text == "_" && tok.tag == .word then pure (.any,[])
      else if tok.tag == .num then
        let digits := (tok.text.replace "_" "").toList.takeWhile Char.isDigit
        if tok.text.contains '.' then pending tok.pos "尚未检查小数模式" else do
          discard <| number mod tok false (some ty)
          pure (.tag (toString ((String.ofList digits).toNat?.getD 0)) [],[])
      else if tok.tag == .str then do
        discard <| requireType tok.pos (.prim "text") (some ty)
        pure (.tag tok.text [],[])
      else if ["true","false","none"].contains tok.text then
        if (constructors mod ty).any (fun cases => (cases.lookup tok.text) == some []) &&
            (if tok.text == "none" then unlift ty != ty else ty == boolTy) then pure (.tag tok.text [],[])
        else err tok.pos "exact-type" "模式的类型不符"
      else pure (.any,[⟨tok.text,ty,false⟩])
    | .variant owner tag payload =>
      let some decl := mod.lookup owner.text | err owner.pos "scope" "找不到枚举类型"
      unless decl.kind == .variant && ty == .named decl.identity do err owner.pos "exact-type" "模式的枚举类型不符"
      let some (_,types) := (decl.variants ++ decl.addedVariants).find? (fun variant => variant.1.text == tag.text)
        | err tag.pos "scope" "找不到变体"
      children tag.text payload types
    | .tuple _ patterns =>
      let some types := tupleElements ty | err pattern.atPos "exact-type" "这里需要元组"
      children "tuple" patterns types

private def specialize (name : String) (arity : Nat) : List Shape → Option (List Shape)
  | .tag actual children :: rest => if actual == name then some (children ++ rest) else none
  | .any :: rest => some (List.replicate arity .any ++ rest)
  | [] => none

private def wildTail : List Shape → Option (List Shape)
  | .any :: rest => some rest
  | _ => none

private def useful (mod : Module) (pos : Pos) : Nat → List (List Shape) → List Shape → List Ty → Result Bool
  | 0, _, _, _ => pending pos "覆盖检查没有结束"
  | fuel+1, rows, query, types => do
    if rows.isEmpty then return true
    if rows.any (·.all (fun pat => match pat with | .any => true | _ => false)) then return false
    let (head :: tail, ty :: rest) := (query, types) | return false
    let recur := useful mod pos fuel
    match head with
    | .tag name children =>
      let payload := ((constructors mod ty).bind (·.lookup name)).getD []
      recur (rows.filterMap (specialize name children.length)) (children ++ tail) (payload ++ rest)
    | .any =>
      if let some cases := constructors mod ty then
        if rows.any (fun row => match row with | .tag .. :: _ => true | _ => false) then
          for (name,payload) in cases do
            let masks := List.replicate payload.length Shape.any
            if ← recur (rows.filterMap (specialize name payload.length)) (masks ++ tail) (payload ++ rest) then return true
          return false
        if cases.isEmpty then return false
      recur (rows.filterMap wildTail) tail rest

private def variantOf (mod : Module) (owner : Token) (tag : Token) : Result (Option (Ty × List Ty)) := do
  let some decl := mod.lookup owner.text | return none
  unless decl.kind == .variant do return none
  let some (_,types) := (decl.variants ++ decl.addedVariants).find? (fun variant => variant.1.text == tag.text) | err tag.pos "scope" "找不到变体"
  return some (.named decl.identity, types)

private def isComponent (mod : Module) : Ty → Bool
  | .named id => (mod.lookupId id).any (·.kind == .component)
  | _ => false

private def appliedType (mod : Module) (locals : List Local) (recur : Term → Option Ty → Result Ty)
    (pos : Pos) (decl : Signature) (params : List Param) (args : List Term)
    (initialBindings : List (String × Ty) := []) (initialWrites : List String := []) : Result Ty := do
  let slots ← argumentSlots pos params args
  let mut writes := initialWrites
  let mut bindings := initialBindings
  for (arg,param) in slots.supplied do
    match param.mode,arg with
    | .val, _ =>
      let ty ← recur arg (instantiate bindings param.ty)
      bindings ← constrain arg.atPos param.ty ty bindings
    | .own,.borrow op _ =>
      if op.text != "move" then err op.pos "argument-only" "需要移交所有权"
      let .borrow _ (.atom token) := arg | err op.pos "argument-only" "只能移交本地变量"
      let loc ← place mod locals (.atom token)
      bindings ← constrain op.pos param.ty loc.ty bindings
    | mode,.borrow op base =>
      unless op.text == "&" do err op.pos "argument-only" "需要传位置"
      discard <| recur base none
      let loc ← place mod locals base
      bindings ← constrain op.pos param.ty loc.ty bindings
      if mode == .inout then
        checkSharedWrite mod loc op.pos
        unless loc.writable do err op.pos "readonly" "需要可写位置"
        if !(loc.name.contains '[') && writes.any (fun old => !(old.contains '[') &&
            (old == loc.name || old.startsWith (loc.name ++ ".") || loc.name.startsWith (old ++ "."))) then
          err op.pos "overlap" "两个可写实参重叠"
        writes := loc.name :: writes
    | _,_ =>
      if let .error issue := recur arg none then
        if issue.rule == "scope" then throw issue
      err arg.atPos "argument-only" "没有按声明的方式传参"
  let some result := instantiate bindings decl.result | pending pos "泛型结果还需上下文定型"
  pure result

private def exitsValue : Nat → Term → Bool
  | fuel+1,.choose _ _ arms => !arms.isEmpty && arms.all (fun arm => exitsValue fuel arm.2)
  | fuel+1,.marked _ value | fuel+1,.valueBlock _ (some value) => exitsValue fuel value
  | _+1,.escapeBlock .. => true
  | _,_ => false

private def infer (mod : Module) (locals : List Local) (fuel : Nat) (term : Term) (want : Option Ty) : Result Ty := do
  let fuel+1 := fuel | pending term.atPos "表达式检查深度不足"
  let recur := infer mod locals fuel
  let ty ← match term with
    | .ifAlias name probe yes no => do
      let .optional mark base := probe | err probe.atPos "conditional-place" "条件别名需要可选位置"
      unless mark.text == "?" do err mark.pos "conditional-place" "条件别名需要 ?"
      let .app (.prim "optional") item ← recur probe none | err mark.pos "exact-type" "需要可选值"
      let loc ← place mod locals base
      let left ← infer mod (⟨name.text,item,loc.writable⟩ :: locals) fuel yes want
      if let some other := no then
        let right ← recur other want
        if left == unlift right then pure right else requireType other.atPos right (some left)
      else pure unitTy
    | .assignmentBlock op target value => do
      let loc ← place mod locals target
      discard <| recur target none
      unless loc.writable do err target.atPos "readonly" "位置不可写"
      if unique mod loc.ty then err value.atPos "unique-copy" "不能赋给不可复制类型的槽"
      if op.text != "=" && !isNumber loc.ty && !(op.text == "+=" && loc.ty == .prim "text") then
        err op.pos "exact-type" "此类型不支持该复合赋值"
      discard <| recur value (some loc.ty)
      pure unitTy
    | .registration registry key value => do
      unless mod.inGenerator do err registry.pos "build-effects" "只能在生成器中登记"
      let some target := lookup mod registry.text | err registry.pos "scope" "找不到注册表"
      unless target.kind == .registry do err registry.pos "exact-type" "登记目标必须是注册表"
      discard <| recur key (some (.prim "text"))
      discard <| recur value (some target.result)
      pure (registryKeyTy target)
    | .labelled label _ => pending label.pos "尚未检查此构造的具名实参"
    | .valueBlock _ none => pure unitTy
    | .valueBlock _ (some value) => recur value want
    | .escapeBlock op value => do
      if mod.inCleanup then err op.pos "defer-exit" "收尾块不能提前退出"
      if op.text == "return" then
        let some target := mod.returnTarget | err op.pos "advice-return" "此处没有返回目标"
        unless mod.returnAllowed do err op.pos "advice-return" "此通知不能返回"
        if let some expr := value then
          discard <| recur expr (some target)
          independent mod locals expr target
        else discard <| requireType op.pos unitTy (some target)
      else unless mod.loopActive do err op.pos "loop-exit" "此处不在循环内"
      let some ty := want | pending op.pos "无正常出口的表达式需要所在上下文"
      pure ty
    | .marked _ inner => recur inner want
    | .atom tok => do
      if tok.tag == .num then number mod tok false want
      else if tok.tag == .str then pure (.prim "text")
      else if ["true","false"].contains tok.text then pure boolTy
      else if tok.text == "none" then
        match want with
        | some ty@(.app (.prim "optional") _) => pure ty
        | _ => pending tok.pos "尚未推导无上下文的 none"
      else if let some loc := locals.find? (·.name == tok.text) then pure loc.ty
      else if let some decl := lookup mod tok.text then
        if decl.kind == .constant then pure decl.result else err tok.pos "not-value" "此名字不是值"
      else pure (← place mod locals term).ty
    | .project (.atom owner) field => do
      if field.text == "name" && (locals.find? (·.name == owner.text)).any (fun slot => slot.ty matches .app (.prim "Id") _) then
        return ← requireType field.pos (.prim "text") want
      if field.text == "value" then
        if let some inner := (locals.find? (·.name == owner.text)).bind (integerPayload ∘ Local.ty) then
          return ← requireType term.atPos inner want
      if let some registry := lookup mod owner.text then
        if registry.kind == .registry then
          unless mod.registryKeys.contains (registry.identity,field.text) do err field.pos "scope" "找不到注册表条目"
          return ← requireType term.atPos (registryKeyTy registry) want
      if let some (ty,types) ← variantOf mod owner field then
        unless types.isEmpty do err field.pos "arity" "构造缺少变体负载"
        pure ty
      else pure (← place mod locals term).ty
    | .project base field => do
      let baseTy ← recur base none
      if field.text == "name" && (baseTy matches .app (.prim "Id") _) then return ← requireType field.pos (.prim "text") want
      if field.text == "value" then
        if let some inner := integerPayload baseTy then return ← requireType term.atPos inner want
      let .named id := baseTy | err field.pos "exact-type" "此类型没有字段"
      let some record := mod.lookupId id | err field.pos "scope" "找不到字段所属类型"
      let some (_,ty) := record.fields.find? (fun entry => entry.1.text == field.text) | err field.pos "scope" "找不到字段"
      pure ty
    | .negative op value => do
      if op.text == "not" then
        discard <| recur value (some boolTy)
        return ← requireType term.atPos boolTy want
      if let .atom tok := value then
        if tok.tag == .num then return ← number mod tok true want
      let ty ← recur value want
      unless isNumber ty do err op.pos "exact-type" "负号需要数值"
      pure ty
    | .borrow op inner => do
      unless op.text == "move" do err op.pos "argument-only" "只能在实参前传位置"
      let .atom _ := inner | err op.pos "argument-only" "只能移交本地集合变量"
      let slot ← place mod locals inner
      unless sharedCollection slot.ty do err op.pos "argument-only" "表达式只能移交集合"
      checkSharedWrite mod slot op.pos
      pure slot.ty
    | .aggregate token true elems => do
      let wanted := want.map unlift >>= tupleElements
      if let some targets := wanted then
        unless elems.length == targets.length do err token.pos "exact-type" "元组分量数不符"
      let types ← elems.zipIdx |>.mapM (fun (elem, index) => recur elem (wanted >>= (·[index]?)))
      if types.any (unique mod) then err token.pos "unique-copy" "元组不能保存不可复制值"
      pure (types.foldl Ty.app (.prim "tuple"))
    | .aggregate token false elems => do
      let target := want.map unlift
      let wanted := match target with
        | some (.app (.prim "array") elem) | some (.app (.app (.prim "fixedArray") elem) _) => some elem
        | _ => none
      let elem ← match wanted, elems with
        | some ty, _ => pure ty
        | none, first::_ => recur first none
        | none, [] => pending token.pos "空数组需要元素类型"
      if unique mod elem then err token.pos "unique-copy" "数组不能保存不可复制值"
      for value in elems do discard <| recur value (some elem)
      if let some ty@(.app (.app (.prim "fixedArray") _) (.prim count)) := target then
        unless count.toNat? == some elems.length do err token.pos "exact-type" "固定数组元素数不符"
        pure ty
      else pure (.app (.prim "array") elem)
    | .index token base key => do
      if let .atom name := base then
        if let some registry := lookup mod name.text then
          if registry.kind == .registry && !(locals.any (·.name == name.text)) then
            discard <| recur key (some (registryKeyTy registry))
            return ← requireType term.atPos registry.result want
      let baseTy ← recur base none
      if baseTy == .prim "entity" then pure (← place mod locals term).ty
      else
        let some (keyTy,elem) := indexed baseTy | pending token.pos "尚未解析此下标读取"
        if baseTy matches .app (.prim "array") _ | .app (.app (.prim "fixedArray") _) _ then
          unless isInteger (← recur key none) do err key.atPos "exact-type" "数组的下标必须是整数"
        else discard <| recur key (some keyTy)
        pure elem
    | .optional token base => do
      let baseTy ← recur base none
      if token.text == "?" then
        if baseTy != unlift baseTy then pure baseTy else pure (.app (.prim "optional") baseTy)
      else
        let .app (.prim "optional") inner := baseTy | err token.pos "exact-type" "解包需要可选值"
        pure inner
    | .record token fields => do
      let some record := lookup mod token.text | err token.pos "scope" "找不到结构类型"
      unless [Kind.record,.uniqueRecord,.component,.resource].contains record.kind do err token.pos "exact-type" "只能构造结构类型"
      let mut supplied := []
      for (key,value) in fields do
        if supplied.contains key.text then err key.pos "duplicate" "字段写了两次"
        let some (_,fieldTy) := record.fields.find? (fun field => field.1.text == key.text) | err key.pos "scope" "找不到字段"
        discard <| recur value (some fieldTy)
        supplied := key.text :: supplied
      if record.fields.any (fun (field,_) => !supplied.contains field.text && (record.fieldDefaults.lookup field.text).isNone) then
        err token.pos "missing-field" "构造缺少字段"
      pure (.named record.identity)
    | .choose token subject arms => do
      let subjectTy ← recur subject none
      let mut rows := []
      let mut types := []
      for (pattern,value) in arms do
        let (shape,bindings) ← patternShape mod (fuel+1) pattern subjectTy
        unless ← useful mod pattern.atPos (4*(fuel+1)) rows [shape] [subjectTy] do
          err pattern.atPos "unreachable" "此分支不可达"
        rows := [shape] :: rows
        if exitsValue (fuel+1) value then
          discard <| infer mod (bindings ++ locals) fuel value (some unitTy)
        else types := (← infer mod (bindings ++ locals) fuel value want) :: types
      if ← useful mod token.pos (4*(fuel+1)) rows [.any] [subjectTy] then
        err token.pos "coverage" "分支没有覆盖全部情况"
      let some first := types.head? | do
        if arms.isEmpty then err token.pos "coverage" "匹配没有分支"
        let some ty := want | pending token.pos "无正常出口的匹配需要所在上下文"
        pure ty
      let target := (types.find? (fun ty => ty != unlift ty)).getD first
      for ty in types do discard <| requireType token.pos ty (some target)
      pure target
    | .memberCall base member args => do
      if let .atom owner := base then
        if !locals.any (·.name == owner.text) then
          let path := owner.text ++ "." ++ member.text
          if (lookup mod path).any (·.kind == .function) then
            return ← recur (.call {member with text := path} args) want
          if path == "world.snapshot" then
            if mod.domain != .sim then err member.pos "domain" "只能在模拟域获取世界快照"
            unless args.isEmpty do err member.pos "arity" "世界快照不接受参数"
            let id := Faux.Core.Id.mk "std.shell" "WorldSnapshot"
            unless (mod.lookupId id).isSome do err member.pos "scope" "找不到世界快照类型"
            return ← requireType member.pos (.named id) want
        if let some (ty,types) ← variantOf mod owner member then
          unless types.length == args.length do err member.pos "arity" "变体负载的实参数量不符"
          for (value,target) in args.zip types do discard <| recur value (some target)
          return ← requireType term.atPos ty want
      if ["add","remove","has"].contains member.text then
        let baseTy ← recur base none
        if baseTy == .prim "entity" then
          let [arg] := args | err member.pos "arity" "需要一个组件实参"
          if member.text == "has" then
            if mod.domain == .any || mod.domain == .gpu then err member.pos "domain" "此域没有世界"
          else unless mod.domain == .sim do err member.pos "domain" "只能在模拟域增删组件"
          if member.text == "add" then
            unless isComponent mod (← recur arg none) do err arg.atPos "exact-type" "需要组件值"
          else
            let .atom component := arg | err arg.atPos "exact-type" "需要组件名称"
            unless (lookup mod component.text).any (·.kind == .component) do err component.pos "scope" "找不到组件"
          return ← requireType term.atPos (if member.text == "has" then boolTy else unitTy) want
      let receiverTy ← recur base none
      if member.text == "clone" && sharedCollection receiverTy then
        unless args.isEmpty do err member.pos "arity" "复制集合不收参数"
        return ← requireType member.pos receiverTy want
      let family ← match receiverTy with
        | .app (.prim "array") _ => pure "Array"
        | .app (.prim "set") _ => pure "Set"
        | .app (.app (.prim "map") _) _ => pure "Map"
        | .app (.app (.prim "orderedMap") _) _ => pure "OrderedMap"
        | _ => pending member.pos "尚未检查此接收者的方法"
      let methodName := "std.core." ++ family ++ "." ++ member.text
      let some method := lookup mod methodName | pending member.pos "尚未检查此集合方法"
      let some receiver := method.params.head? | err member.pos "arity" "方法缺少接收者"
      unless receiver.name.text == "self" do err member.pos "argument-only" "点调用需要 self 参数"
      let bindings ← constrain base.atPos receiver.ty receiverTy []
      let mut writes := []
      if receiver.mode == .inout then
        let .ok loc := place mod locals base | err base.atPos "readonly" "方法需要可写的接收者"
        unless loc.writable do err base.atPos "readonly" "方法需要可写的接收者"
        checkSharedWrite mod loc base.atPos
        writes := [loc.name]
      appliedType mod locals recur member.pos method method.params.tail args bindings writes
    | .binary op left right => do
      if op.text == "??" then
        let .app (.prim "optional") inner ← recur left none | err op.pos "exact-type" "`??` 左侧需要可选值"
        discard <| recur right (some inner)
        pure inner
      else if ["<<",">>"].contains op.text then
        let lhs ← recur left (want.map unlift)
        let rhs ← recur right none
        unless isInteger lhs && isInteger rhs do err op.pos "exact-type" "移位需要整数"
        pure lhs
      else if op.text == ".." then
        let lhs ← recur left none
        unless (match lhs with | .prim name => (intInfo name).isSome | _ => false) do
          err left.atPos "exact-type" "区间需要整数端点"
        discard <| recur right (some lhs)
        pure (.app (.prim "range") lhs)
      else
        let comparison := ["==","!=","<",">","<=",">="].contains op.text
        let logical := ["and","or"].contains op.text
        let mut hint := if logical then some boolTy else if comparison then none else want.map unlift
        if hint.isNone then
          if let .ok loc := place mod locals right then hint := some loc.ty
        let lhs ← recur left hint
        discard <| recur right (some lhs)
        if !logical && !["==","!="].contains op.text && !isNumber lhs && !(op.text == "+" && lhs == .prim "text") then
          pending op.pos "尚未检查非数值运算"
        pure (if comparison || logical then boolTy else lhs)
    | .call name args => do
      let some decl := lookup mod name.text | do
        if name.text == "schedule" then
          unless mod.domain == .sim do err name.pos "domain" "只能在模拟域安排动作"
          let [action,.labelled label frames] := args | err name.pos "arity" "安排动作需要调用和 frames 参数"
          unless label.text == "frames" do err label.pos "arity" "帧数参数名必须是 frames"
          let .call target supplied := action | err action.atPos "exact-type" "需要动作调用"
          let some queued := lookup mod target.text | err target.pos "scope" "找不到动作"
          unless queued.kind == .action do err target.pos "exact-type" "入队目标不是动作"
          let slots ← argumentSlots target.pos queued.params supplied
          let mut bindings := []
          for (arg,param) in slots.supplied do
            if param.mode != .val || (arg matches .borrow ..) then err arg.atPos "queue-owned" "动作入队不能传位置或所有权"
            let ty ← recur arg (instantiate bindings param.ty)
            if unique mod ty then err arg.atPos "queue-owned" "动作入队不能携带不可复制值"
            bindings ← constrain arg.atPos param.ty ty bindings
          unless isInteger (← recur frames none) do err frames.atPos "exact-type" "帧数必须是整数"
          return ← requireType term.atPos unitTy want
        let numeric := Ty.prim name.text
        if ["Map","Set","OrderedMap"].contains name.text then
          unless args.isEmpty do err name.pos "arity" "空集合构造不收参数"
          let some ty := want | pending name.pos "空集合构造需要元素类型"
          match name.text,ty with
          | "Map", .app (.app (.prim "map") _) _ | "OrderedMap", .app (.app (.prim "orderedMap") _) _ | "Set", .app (.prim "set") _ => return ty
          | _,_ => err name.pos "exact-type" "集合构造与期望类型不符"
        if isNumber numeric then
          let [arg] := args | err name.pos "arity" "转换需要一个实参"
          unless isNumber (← recur arg none) do err arg.atPos "exact-type" "转换需要数值"
          return ← requireType term.atPos numeric want
        if name.text == "spawn" then
          unless mod.domain == .sim do err name.pos "domain" "只能在模拟域生成实体"
          for arg in args do
            unless isComponent mod (← recur arg none) do err arg.atPos "exact-type" "需要组件值"
          return ← requireType term.atPos (.prim "entity") want
        if name.text == "destroy" then
          unless mod.domain == .sim do err name.pos "domain" "只能在模拟域销毁实体"
          let [arg] := args | err name.pos "arity" "销毁需要一个实体"
          discard <| recur arg (some (.prim "entity"))
          return ← requireType term.atPos unitTy want
        if ["query","pairs","inputs","events","schedule","todo","Map","Set","OrderedMap","Id","Wrap","Sat","Array","Text","Entity","bool","world"].contains name.text then
          pending name.pos "尚未检查此内建调用"
        if locals.any (·.name == name.text) then err name.pos "exact-type" "局部值不是函数"
        err name.pos "scope" s!"找不到名字 `{name.text}`"
      unless decl.kind == .function do err name.pos "exact-type" "此名字不是函数"
      appliedType mod locals recur name.pos decl decl.params args
  requireType term.atPos ty want

private def validTy (mod : Module) (pos : Pos) : Ty → Result Unit
  | .app (.prim "Id") (.named id) => do
    unless (mod.lookupId id).any (·.kind == .registry) do err pos "scope" "找不到注册表类型"
  | .named id => do
    let some decl := mod.lookupId id | err pos "scope" s!"找不到类型 `{id.name}`"
    unless [Kind.record,.uniqueRecord,.resource,.component,.variant].contains decl.kind do
      err pos "not-type" s!"`{id.name}` 不是类型"
  | .app head arg => do validTy mod pos head; validTy mod pos arg
  | _ => pure ()

private def transfers (outer : List String) : Nat → Term → List String → Result (List String)
  | 0,term,_ => pending term.atPos "移交分析深度不足"
  | fuel+1,term,moved => do
    let visit := transfers outer fuel
    match term with
    | .ifAlias name probe yes no => do
      let initial ← visit probe moved
      let left ← transfers (outer.erase name.text) fuel yes (initial.erase name.text)
      let right ← if let some other := no then visit other initial else pure initial
      return ((left.erase name.text) ++ initial.filter (· == name.text) ++ right).eraseDups
    | .assignmentBlock _ target value | .registration _ target value => visit value (← visit target moved)
    | .labelled _ value => visit value moved
    | .valueBlock _ none | .escapeBlock _ none => pure moved
    | .valueBlock _ (some value) | .escapeBlock _ (some value) => visit value moved
    | .atom name =>
      if name.tag == .word && moved.contains name.text then err name.pos "after-move" "这个变量已经交出"
      return moved
    | .borrow op (.atom name) =>
      let used ← visit (.atom name) moved
      unless op.text == "move" do return used
      if outer.contains name.text then err op.pos "after-move" "循环内不能交出外部变量"
      return name.text :: used
    | .project base _ | .negative _ base | .borrow _ base | .optional _ base | .marked _ base => visit base moved
    | .binary _ left right | .index _ left right => visit right (← visit left moved)
    | .call _ args => args.foldlM (fun state arg => visit arg state) moved
    | .memberCall base _ args => args.foldlM (fun state arg => visit arg state) (← visit base moved)
    | .aggregate _ _ args => args.foldlM (fun state arg => visit arg state) moved
    | .record _ fields => fields.foldlM (fun state field => visit field.2 state) moved
    | .choose _ subject arms =>
      let initial ← visit subject moved
      let mut after := []
      for (_,value) in arms do
        let moved ← visit value initial
        unless exitsValue (fuel+1) value do after := moved ++ after
      return after.eraseDups

private def mergeBranches (pos : Pos) (lhs rhs : Option Ty) : Result (Option Ty) := do
  match lhs, rhs with
  | none, ty | ty, none => pure ty
  | some left, some right =>
    if left == right || left == unlift right then pure (some right)
    else if right == unlift left then pure (some left)
    else err pos "exact-type" "两个正常分支的结果类型不同"

private def boolCondition (mod : Module) (fuel : Nat) (locals : List Local) (term : Term) : Result Unit := do
  let ty ← infer mod locals fuel term none
  unless ty == boolTy do err term.atPos "bool-condition" "条件需要 bool"

private def checkConditions (mod : Module) (fuel : Nat) (clauses : List Condition)
    (initial : List Local) (consumed outer : List String) : Result (List Local × List String × List String) := do
  let mut locals := initial
  let mut moved := consumed
  let mut failed := consumed
  let mut bound := []
  for clause in clauses do
    let term := match clause with | .test term | .bind _ _ term => term
    moved ← transfers (outer.filter (fun name => !bound.contains name)) fuel term moved
    failed := (failed ++ moved.filter (fun name => !bound.contains name)).eraseDups
    match clause with
    | .test term => boolCondition mod fuel locals term
    | .bind name isAlias term =>
      let ty ← infer mod locals fuel term none
      let .app (.prim "optional") inner := ty | pending term.atPos "尚未检查非可选值的条件模式"
      let writable ← if isAlias then do
        let .optional mark target := term | err term.atPos "conditional-place" "条件别名需要 `?`"
        unless mark.text == "?" do err mark.pos "conditional-place" "条件别名需要 `?`"
        pure (← place mod locals target).writable
      else pure false
      locals := ⟨name.text,inner,writable⟩ :: locals
      moved := moved.erase name.text
      bound := name.text :: bound
  return (locals,moved,failed)

private def queryBindings (pattern : MatchPattern) (row : List (Ty × Bool)) : Result (List Local) := do
  match pattern with
  | .atom name =>
    if name.text == "_" then return []
    unless name.tag == .word do err name.pos "exact-type" "查询绑定必须是不可失败的模式"
    if row.any Prod.snd then pending name.pos "尚未检查带位置的整行绑定"
    return [⟨name.text,row.foldl (fun ty field => .app ty field.1) (.prim "tuple"),false⟩]
  | .tuple start items =>
    if items.length != row.length then err start.pos "arity" "查询模式的项数与结果行不符"
    let bindings ← (items.zip row).filterMapM fun (item,(ty,writable)) => do
      let .atom name := item | pending item.atPos "尚未检查嵌套查询模式"
      if name.text == "_" then pure none
      else if name.tag == .word then pure (some ⟨name.text,ty,writable⟩)
      else err name.pos "exact-type" "查询绑定必须是不可失败的模式"
    unless (bindings.map Local.name).eraseDups.length == bindings.length do err start.pos "duplicate" "查询模式绑定了重名变量"
    return bindings
  | _ => err pattern.atPos "exact-type" "查询绑定必须是不可失败的模式"

private def pairedBindings (row : List (Ty × Bool)) : Nat → MatchPattern → Result (List Local)
  | 0,pattern => queryBindings pattern row
  | depth+1,pattern => do
    match pattern with
    | .tuple start [left,right] =>
      let bound ← pairedBindings row depth left
      let more ← pairedBindings row depth right
      if more.any (fun slot => bound.any (·.name == slot.name)) then err start.pos "duplicate" "配对模式绑定了重名变量"
      return bound ++ more
    | .atom name =>
      if name.text == "_" then return []
      let base := row.foldl (fun ty field => Ty.app ty field.1) (.prim "tuple")
      let pair := fun (ty : Ty) => Ty.app (.app (.prim "tuple") ty) ty
      if row.any Prod.snd then pending name.pos "尚未检查包含位置的整对绑定"
      let nested := (List.range depth).foldl (fun ty _ => pair ty) base
      return ← queryBindings pattern [(nested,false),(nested,false)]
    | _ => err pattern.atPos "arity" "配对模式需要两项"

private def collectionSlots (mod : Module) (exprFuel : Nat) (locals : List Local) (pattern : MatchPattern) (source : Term) : Result (List Local) := do
  let check := infer mod locals exprFuel
  let registry : Option Signature := match source with
    | .atom name => if locals.any (·.name == name.text) then none else (lookup mod name.text).filter (fun (decl : Signature) => decl.kind == .registry)
    | _ => none
  let bindings : List Local ← if let some decl := registry then do
      let rowTy := Ty.app (.app (.prim "tuple") (registryKeyTy decl)) decl.result
      pure (← patternShape mod exprFuel pattern rowTy).2
    else do
      let writable := (place mod locals source).toOption.any Local.writable
      match ← check source none with
      | .app (.prim "array") elem | .app (.app (.prim "fixedArray") elem) _ =>
        let (_,slots) ← patternShape mod exprFuel pattern elem
        pure (slots.map fun (slot : Local) => {slot with writable})
      | .app (.prim "set") elem => pure (← patternShape mod exprFuel pattern elem).2
      | .app (.app (.prim "orderedMap") key) value => queryBindings pattern [(key,false),(value,writable)]
      | .app (.app (.prim "map") _) _ => err source.atPos "map-iteration" "Map 只能查找，不能遍历"
      | _ => err source.atPos "exact-type" "此类型不能用 for 遍历"
  return bindings

private def querySlots (mod : Module) (token : Token) (pairs : Nat) (pattern : MatchPattern) (terms : List (Token × String)) : Result (List Local) := do
  if mod.domain == .any || mod.domain == .gpu then err token.pos "domain" "此域没有世界"
  let mut row := [(.prim "entity",false)]
  for (name,access) in terms do
    let some component := lookup mod name.text | err name.pos "scope" "找不到组件"
    unless component.kind == .component do err name.pos "exact-type" "查询项必须是组件"
    if access == "write" && mod.domain != .sim then err name.pos "readonly" "此域不能查询可写组件"
    let ty := Ty.named component.identity
    if access != "exclude" then
      row := row ++ [(if access == "optional" then .app (.prim "optional") ty else ty, access == "write")]
  let bindings ← pairedBindings row pairs pattern
  return bindings

def rangeType (mod : Module) (exprFuel : Nat) (locals : List Local) (first last : Term) : Result Ty := do
  let check := infer mod locals exprFuel
  let ty ← match first with
    | .atom tok =>
      if tok.tag == .num && tok.text.toNat?.isSome then do
        let endpoint ← check last none
        check first (some endpoint)
      else check first none
    | _ => check first none
  unless (match ty with | .prim prim => (intInfo prim).isSome | _ => false) do
    err first.atPos "exact-type" "区间需要整数端点"
  discard <| check last (some ty)
  return ty

private def checkBlock (mod : Module) (decl : Signature) (exprFuel : Nat) :
    Nat → List Command → List Local → List String → Option (List String) → Option Ty → Result (Option Ty × List String × Bool)
  | 0, _, _, _, _, _ => pending decl.name.pos "块检查深度不足"
  | fuel+1, body, initial, consumed, loopOuter, expected => do
   let mut locals := initial
   let mut moved := consumed
   let mut outer := loopOuter
   let mut scope := mod
   let mutate := fun (prior current : List String) => (prior ++ current).eraseDups
   let mut result := unitTy
   let mut falls := true
   let mut breaks := false
   for (cmd,index) in body.zipIdx do
    let cmd := cmd.unmarked
    let mod := {scope with returnTarget := some decl.result, returnAllowed := decl.allowReturn, loopActive := outer.isSome}
    let recur := checkBlock mod decl exprFuel fuel
    let check := infer mod locals exprFuel
    let transfer := transfers (outer.getD []) exprFuel
    let hint := if index+1 == body.length then expected else none
    result := unitTy
    match cmd with
    | .anchored label _ => err label.pos "duplicate" "同一语句不能多次标记"
    | .cleanup inner =>
      discard <| checkBlock {mod with inCleanup := true} decl exprFuel fuel inner locals moved outer none
    | .withTicket name issuer inner =>
      moved ← transfer issuer moved
      let ty ← check issuer none
      let target := match issuer with
        | .call routine _ => lookup mod routine.text
        | .memberCall (.atom owner) member _ => lookup mod (owner.text ++ "." ++ member.text)
        | _ => none
      unless unique mod ty && target.any (·.isExternal) do err name.pos "ticket-escape" "with 需要外部函数签发的不可复制值"
      let (exit,after,innerBreak) ← recur inner (⟨name.text,ty,false⟩ :: locals) (moved.erase name.text) (outer.map (·.erase name.text)) hint
      breaks := breaks || (falls && innerBreak)
      if let some ty := exit then
        if unique mod ty then err name.pos "ticket-escape" "票据不能离开 with 块"
        result := ty
        moved := (after.erase name.text) ++ (moved.filter (· == name.text))
      else falls := false
    | .inputs name record inner =>
      let some input := lookup mod record.text | err record.pos "scope" "找不到输入结构"
      unless [Kind.record,.variant].contains input.kind do err record.pos "scope" "找不到输入类型"
      let innerLocals := ⟨name.text,.named input.identity,false⟩ :: locals
      discard <| recur inner innerLocals (moved.erase name.text) (some ((locals.map Local.name).erase name.text)) none
    | .events name event inner =>
      if mod.domain == .any || mod.domain == .gpu then err event.pos "domain" "此域没有世界"
      let some eventDecl := lookup mod event.text | err event.pos "scope" "找不到事件类型"
      unless eventDecl.isEvent do err event.pos "exact-type" "这里需要事件类型"
      let innerLocals := ⟨name.text,.named eventDecl.identity,false⟩ :: locals
      discard <| recur inner innerLocals (moved.erase name.text) (some ((locals.map Local.name).erase name.text)) none
    | .emit token value =>
      unless mod.domain == .sim do err token.pos "domain" "只能在模拟域发出事件"
      moved ← transfer value moved
      let .named id ← check value none | err value.atPos "exact-type" "需要事件值"
      unless (mod.lookupId id).any (·.isEvent) do err value.atPos "exact-type" "需要事件值"
    | .collectionEach pattern source inner =>
      moved ← transfer source moved
      let bindings ← collectionSlots mod exprFuel locals pattern source
      let names := bindings.map Local.name
      discard <| recur inner (bindings ++ locals) (moved.filter (fun name => !names.contains name))
        (some ((locals.map Local.name).filter (fun name => !names.contains name))) none
    | .queryEach token pairs pattern terms inner =>
      let bindings ← querySlots mod token pairs pattern terms
      let names := bindings.map Local.name
      discard <| recur inner (bindings ++ locals) (moved.filter (fun name => !names.contains name))
        (some ((locals.map Local.name).filter (fun name => !names.contains name))) none
    | .range name first last inner =>
      moved ← transfer last (← transfer first moved)
      let ty ← rangeType mod exprFuel locals first last
      let innerLocals := ⟨name.text,ty,false⟩ :: locals
      discard <| recur inner innerLocals (moved.erase name.text) (some ((locals.map Local.name).erase name.text)) none
    | .repeatDo inner =>
      let (_,_,hasExit) ← recur inner locals moved (some (locals.map Local.name)) none
      falls := falls && hasExit
    | .whileDo condition inner =>
      moved ← transfers (locals.map Local.name) exprFuel condition moved
      boolCondition mod exprFuel locals condition
      discard <| recur inner locals moved (some (locals.map Local.name)) none
    | .conditional token clauses yes no =>
      let (inner,passed,failed) ← checkConditions mod exprFuel clauses locals moved (outer.getD [])
      let names := (inner.take (inner.length-locals.length)).map Local.name
      let (left,leftMoved,leftBreak) ← recur yes inner passed (outer.map (·.filter (fun name => !names.contains name))) hint
      let (right,rightMoved,rightBreak) ← recur no locals failed outer hint
      breaks := breaks || (falls && (leftBreak || rightBreak))
      moved := mutate (if left.isSome then mutate (failed.filter names.contains) (leftMoved.filter (fun name => !names.contains name)) else [])
        (if right.isSome then rightMoved else [])
      if no.isEmpty && hint.isNone then pure () else
        let merged ← mergeBranches token.pos left right
        if let some ty := merged then result := ty else falls := false
    | .guardElse token clauses otherwise =>
      let (inner,passed,failed) ← checkConditions mod exprFuel clauses locals moved (outer.getD [])
      let (exits, _, elseBreak) ← recur otherwise locals failed outer none
      breaks := breaks || (falls && elseBreak)
      if exits.isSome then err token.pos "guard-exit" "guard 的 else 必须退出"
      let names := (inner.take (inner.length-locals.length)).map Local.name
      locals := inner
      moved := passed
      outer := outer.map (·.filter (fun name => !names.contains name))
    | .loopExit token =>
      if mod.inCleanup then err token.pos "defer-exit" "收尾块不能跳出或继续循环"
      if outer.isNone then err token.pos "loop-exit" "此处不在循环内"
      breaks := breaks || (falls && token.text == "break")
      falls := false
    | .eval term =>
      moved ← transfer term moved
      result ← check term hint
      if unique mod result then err term.atPos "unique-copy" "不可复制值不能作为普通语句结果；签发的值须用 with 持有"
      if hint.isSome then independent mod locals term result
    | .bind pattern writable ty value =>
      moved ← transfer value moved
      let ty := ty.map mod.resolveType
      if let some target := ty then validTy mod pattern.atPos target
      let inferred ← check value ty
      if writable then independent mod locals value inferred
      if unique mod inferred then
        unless value matches .record .. do err value.atPos "unique-copy" "不能复制已有的不可复制值"
      let (shape,bindings) ← patternShape mod exprFuel pattern inferred
      if ← useful mod pattern.atPos (4*exprFuel) [[shape]] [.any] [inferred] then
        err pattern.atPos "coverage" "局部绑定的模式必须不可失败"
      let names := bindings.map Local.name
      if !writable && sharedCollection inferred && !names.isEmpty then
        if let .ok source := place mod locals value then
          scope := {scope with sharedSources := (source.name,value.atPos) :: scope.sharedSources}
      locals := (bindings.map (fun binding => {binding with writable})) ++ locals
      moved := moved.filter (fun name => !names.contains name)
      outer := outer.map (·.filter (fun name => !names.contains name))
    | .assign term op value =>
      moved ← transfer value (← transfer term moved)
      let loc ← place mod locals term
      checkSharedWrite mod loc op.pos
      discard <| check term none
      unless loc.writable do err term.atPos "readonly" "位置不可写"
      if op.text != "=" && !isNumber loc.ty && !(op.text == "+=" && loc.ty == .prim "text") then
        err op.pos "exact-type" "此类型不支持该复合赋值"
      discard <| check value (some loc.ty)
      independent mod locals value loc.ty
      if unique mod loc.ty then err value.atPos "unique-copy" "不能赋给不可复制类型的槽"
    | .alias name target =>
      moved ← transfer target moved
      let loc ← place mod locals target
      discard <| check target none
      locals := {loc with name := name.text} :: locals
      moved := moved.erase name.text
      outer := outer.map (·.erase name.text)
    | .ret tok value =>
      if mod.inCleanup then err tok.pos "defer-exit" "收尾块不能返回"
      unless decl.allowReturn do err tok.pos "advice-return" "前置和后置通知不能返回"
      if let some value := value then
        moved ← transfer value moved
        discard <| check value (some decl.result)
        if unique mod decl.result then err value.atPos "unique-copy" "不能把不可复制值交作返回值"
        independent mod locals value decl.result
      else discard <| requireType tok.pos unitTy (some decl.result)
      falls := false
    | .suspend tok _ => if mod.inCleanup then err tok.pos "defer-exit" "收尾块不能让出"
    | .startTask token target args =>
      unless mod.domain == .sim do err token.pos "domain" "只能在模拟域启动任务"
      let some task := lookup mod target.text | err target.pos "scope" "找不到任务"
      unless task.kind == .task do err target.pos "exact-type" "启动目标必须是任务"
      if task.params.any (·.mode != .val) then
        discard <| appliedType mod locals check target.pos task task.params args
        for arg in args do moved ← transfer arg moved
        continue
      let slots ← argumentSlots target.pos task.params args
      let mut bindings := []
      for (arg,param) in slots.supplied do
        if param.mode != .val || (arg matches .borrow ..) then err arg.atPos "queue-owned" "任务入队不能传位置或所有权"
        moved ← transfer arg moved
        let ty ← check arg (instantiate bindings param.ty)
        if unique mod ty then err arg.atPos "queue-owned" "任务入队不能携带不可复制值"
        bindings ← constrain arg.atPos param.ty ty bindings
    | .register token registry key value =>
      unless decl.kind == .generator do err token.pos "build-effects" "只能在数据阶段登记"
      let some target := lookup mod registry.text | err registry.pos "scope" "找不到注册表"
      unless target.kind == .registry do err registry.pos "exact-type" "登记目标必须是注册表"
      moved ← transfer value (← transfer key moved)
      discard <| check key (some (.prim "text"))
      discard <| check value (some target.result)
   return (if falls then some result else none, moved.filter (fun name => initial.any (·.name == name)), breaks)

def initializer (decl : Signature) (tokens : List Token) : Result Term := do
  let (term, state) ← (expression (tokens.length+1) 0).run ⟨tokens,(tokens.getLast?).map Token.pos |>.getD decl.name.pos⟩
  if let some next := state.rest.head? then
    if ["fn","task","action","struct","phase","system","const"].contains next.text && next.tag == .word then
      err next.pos "syntax" "声明之间缺少分隔"
  if !state.rest.isEmpty then pending term.atPos "尚未检查初值的表达式后缀" else pure term

def validateSyntax (pkg : String) (decl : Signature) : Result Unit := do
  if let some tokens := decl.initial then
    if let .error issue := initializer decl tokens then
      if issue.rule == "syntax" then throw issue
  if let some tokens := decl.body then
    if let .error issue := (commands pkg decl.vars).run ⟨tokens,decl.name.pos⟩ then
      if issue.rule == "syntax" then throw issue

private def valueTree : Nat → Term → Bool
  | 0, _ => false
  | fuel+1, term =>
    let recur := valueTree fuel
    match term with
    | .atom _ => true
    | .project (.atom root) _ => root.text != "world"
    | .project base _ | .negative _ base | .optional _ base | .marked _ base => recur base
    | .binary _ lhs rhs => recur lhs && recur rhs
    | .aggregate _ _ items => items.all recur
    | .record _ fields => fields.all (fun (_,init) => recur init)
    | _ => false

private def fallbackExits (context : Module) (shape : Signature) : Nat → Term → Result Unit
  | 0, term => pending term.atPos "回退检查深度不足"
  | fuel+1, term => do
    match term with
    | .choose _ _ arms => for (_,value) in arms do fallbackExits context shape fuel value
    | .valueBlock _ (some value) | .marked _ value => fallbackExits context shape fuel value
    | .project (.atom owner) tag | .memberCall (.atom owner) tag _ =>
      let some decl := lookup context owner.text | do
        if context.adjustments.any (fun patch => patch.name.text == owner.text) then
          err owner.pos "not-value" "补丁名不能当作值来用"
        err owner.pos "scope" "找不到回退的枚举类型"
      unless decl.identity == shape.identity && (shape.variants ++ shape.addedVariants).any (·.1.text == tag.text) do
        err tag.pos "fallback-order" "回退必须构造本枚举中更早的变体"
    | _ => err term.atPos "fallback-order" "回退出口必须直接构造更早的变体"

def checkExtension (mod : Module) (extension : Extension) : Result Signature := do
  let token := extension.target
  let some target := lookup mod token.text | err token.pos "scope" "找不到扩展目标"
  let mut shape := target
  let mut context := mod
  let mut tags := (target.variants ++ target.addedVariants).map (·.1.text)
  for member in extension.members do
    if let .variant name _ _ := member then
      if tags.contains name.text then err token.pos "duplicate" "扩展变体重名"
      tags := name.text :: tags
  for member in extension.members do
    match member with
    | .field name ty initial =>
      unless [Kind.record,.uniqueRecord,.component,.resource].contains shape.kind do
        err name.pos "exact-type" "只能给结构增加字段"
      if shape.fields.any (fun (field,_) => field.text == name.text) then err name.pos "duplicate" "扩展字段重名"
      let some tokens := initial | err name.pos "extension-default" "新增字段必须有默认值"
      let resolved := context.resolveType ty
      validTy context name.pos resolved
      if unique context resolved then err name.pos "unique-copy" "新增字段不能保存不可复制值"
      let term ← initializer shape tokens
      unless valueTree (tokens.length+1) term do pending term.atPos "尚未检查扩展字段默认值的效果"
      discard <| infer context [] (tokens.length+1) term (some resolved)
    | .variant name payload fallback =>
      unless shape.kind == .variant do err name.pos "exact-type" "只能给枚举增加变体"
      let some fallback := fallback | err token.pos "fallback-order" "扩展变体必须有回退"
      let mut locals := []
      for (binding,ty) in payload do
        let resolved := context.resolveType ty
        validTy context name.pos resolved
        if unique context resolved then err name.pos "unique-copy" "新增变体不能保存不可复制值"
        if let some slot := binding then
          if locals.any (·.name == slot.text) then err slot.pos "duplicate" "变体负载重名"
          locals := ⟨slot.text,resolved,false⟩ :: locals
      let term ← initializer shape fallback
      fallbackExits context shape (fallback.length+1) term
      discard <| infer context locals (fallback.length+1) term (some (.named shape.identity))
    shape := addMembers context shape [member]
    context := context.overlay [shape]
  return shape

private def constantAmount (mod : Module) : Nat → Term → Bool
  | 0, _ => false
  | fuel+1, term =>
    let recur := constantAmount mod fuel
    match term with
    | .atom token => token.tag == .num || (mod.lookup token.text).any (·.kind == .constant)
    | .negative _ inner | .marked _ inner => recur inner
    | .binary op lhs rhs => ["+","-","*","/","%"].contains op.text && recur lhs && recur rhs
    | _ => false

private def parameterScope (target : Signature) : List Local := target.params.reverse.map fun param =>
  ⟨param.name.text,param.ty,param.mode == .inout⟩

private def markedScopes (target : Signature) (label : Token) (initSlot : Bool) (size : Nat) :
    Nat → Module → List Local → List Command → Result (List (Ty × List Local))
  | 0,_,_,_ => pending label.pos "选择器作用域过深"
  | fuel+1,owner,initial,body => do
  let mut locals := initial
  let mut found := []
  for (cmd,index) in body.zipIdx do
    if let .anchored mark _ := cmd then
      if !initSlot && mark.text == label.text then return [(unitTy,locals)]
    let cmd := cmd.unmarked
    match cmd with
    | .alias name source =>
      let loc ← place owner locals source
      locals := {loc with name := name.text} :: locals
    | .bind (.atom name) writable annotation value =>
      let actual ← infer owner locals size value (annotation.map owner.resolveType)
      if initSlot && name.text == label.text then found := (actual,locals) :: found
      if let .marked tag _ := value then
        if !initSlot && tag.text == label.text then return [(actual,locals)]
      locals := ⟨name.text,actual,writable⟩ :: locals
    | .eval value | .ret _ (some value) =>
      if let .marked name inner := value then
        if !initSlot && name.text == label.text then
          let expected := if target.result != unitTy && ((!owner.loopActive && index+1 == body.length) || (cmd matches .ret ..)) then some target.result else none
          return [(← infer owner locals size inner expected,locals)]
    | .range name first last inner =>
      let ty ← rangeType owner size locals first last
      found := found ++ (← markedScopes target label initSlot size fuel {owner with loopActive := true} (⟨name.text,ty,false⟩ :: locals) inner)
      if !initSlot && !found.isEmpty then return found
    | .repeatDo inner | .whileDo _ inner =>
      found := found ++ (← markedScopes target label initSlot size fuel {owner with loopActive := true} locals inner)
    | .inputs name record inner | .events name record inner =>
      let some shape := owner.lookup record.text | err record.pos "scope" "找不到迭代项类型"
      found := found ++ (← markedScopes target label initSlot size fuel {owner with loopActive := true} (⟨name.text,.named shape.identity,false⟩ :: locals) inner)
    | .collectionEach pattern source inner =>
      let slots ← collectionSlots owner size locals pattern source
      found := found ++ (← markedScopes target label initSlot size fuel {owner with loopActive := true} (slots ++ locals) inner)
    | .queryEach token pairs pattern terms inner =>
      let slots ← querySlots owner token pairs pattern terms
      found := found ++ (← markedScopes target label initSlot size fuel {owner with loopActive := true} (slots ++ locals) inner)
    | .conditional _ tests yes no =>
      let (passed,_,_) ← checkConditions owner size tests locals [] []
      found := found ++ (← markedScopes target label initSlot size fuel owner passed yes)
      found := found ++ (← markedScopes target label initSlot size fuel owner locals no)
    | _ => if initSlot then pending label.pos "尚未检查嵌套局部绑定的选择器"
  return found

private def adjustmentType (owner : Module) (target : Signature) (label : Token) (initSlot : Bool) : Result (Ty × List Local) := do
  let owner := {owner with returnTarget := target.body.map (fun _ => target.result), returnAllowed := target.allowReturn}
  let some tokens := target.body <|> target.initial | err label.pos "selector-count" "目标没有表达式节点"
  let labels := (tokens.zip (tokens.drop 1)).filter fun (marker,name) =>
    marker.tag == .sym && marker.text == "#" && name.tag == .word && name.text == label.text
  if !initSlot && labels.length != 1 then err label.pos "selector-count" "选择器必须恰好选中一个节点"
  if target.kind == .constant then
    let .marked name _ ← initializer target tokens | pending label.pos "尚未检查嵌套表达式选择器"
    unless name.text == label.text do pending label.pos "尚未检查嵌套表达式选择器"
    if initSlot then err label.pos "selector-count" "常量没有局部绑定"
    return (target.result,[])
  let (body,_) ← (commands owner.pkg target.vars).run ⟨tokens,target.name.pos⟩
  let found ← markedScopes target label initSlot (tokens.length+1) (tokens.length+1) owner (parameterScope target) body
  if let [site] := found then return site
  if initSlot then err label.pos "selector-count" "初值选择器必须恰好选中一个节点"
  pending label.pos "尚未检查嵌套表达式选择器"

private abbrev CallSites := Array (List Local)

private def termSites (owner : Module) (callee : Signature) (exprFuel : Nat) :
    Nat → List Local → Term → CallSites → Result CallSites
  | 0,_,term,_ => pending term.atPos "调用位置嵌套过深"
  | fuel+1,locals,term,sites => do
    let recur := termSites owner callee exprFuel fuel
    let visit := recur locals
    let many := fun (items : List Term) (acc : CallSites) => items.foldlM (fun acc item => visit item acc) acc
    let hit := fun (path : String) (acc : CallSites) =>
      if (owner.lookup path).any (·.identity == callee.identity) then acc.push locals else acc
    match term with
    | .atom _ => return sites
    | .call name args => return hit name.text (← many args sites)
    | .memberCall base member args =>
      let acc ← many args (← visit base sites)
      if let .atom root := base then
        if !locals.any (·.name == root.text) then return hit (root.text ++ "." ++ member.text) acc
      return acc
    | .record _ fields => many (fields.map Prod.snd) sites
    | .aggregate _ _ items => many items sites
    | .ifAlias name probe yes no =>
      let acc ← visit probe sites
      let .optional _ base := probe | pending probe.atPos "尚未定位条件别名"
      let .app (.prim "optional") ty ← infer owner locals exprFuel probe none | err probe.atPos "exact-type" "需要可选值"
      let loc ← place owner locals base
      many no.toList (← recur (⟨name.text,ty,loc.writable⟩ :: locals) yes acc)
    | .choose _ subject arms =>
      let ty ← infer owner locals exprFuel subject none
      arms.foldlM (fun acc (pattern,value) => do
        let (_,bindings) ← patternShape owner exprFuel pattern ty
        recur (bindings ++ locals) value acc) (← visit subject sites)
    | .binary _ lhs rhs | .assignmentBlock _ lhs rhs | .registration _ lhs rhs | .index _ lhs rhs => many [lhs,rhs] sites
    | .valueBlock _ value | .escapeBlock _ value => many value.toList sites
    | .labelled _ value | .marked _ value | .borrow _ value | .optional _ value | .negative _ value | .project value _ => visit value sites

private def blockSites (owner : Module) (callee : Signature) (exprFuel : Nat) :
    Nat → List Local → List Command → CallSites → Result CallSites
  | 0,_,_,_ => pending callee.name.pos "调用位置嵌套过深"
  | fuel+1,initial,body,initialSites => do
    let recur := blockSites owner callee exprFuel fuel
    let term := termSites owner callee exprFuel exprFuel
    let mut locals := initial
    let mut sites := initialSites
    for cmd in body do
      let visit := term locals
      match cmd.unmarked with
      | .anchored mark _ => err mark.pos "duplicate" "同一语句不能多次标记"
      | .bind pattern writable annotation value =>
        sites ← visit value sites
        let ty ← infer owner locals exprFuel value (annotation.map owner.resolveType)
        let (_,slots) ← patternShape owner exprFuel pattern ty
        locals := slots.map (fun slot => {slot with writable}) ++ locals
      | .alias name value =>
        sites ← visit value sites
        locals := {(← place owner locals value) with name := name.text} :: locals
      | .eval value | .emit _ value | .ret _ (some value) => sites ← visit value sites
      | .assign lhs _ rhs | .register _ _ lhs rhs => sites ← visit rhs (← visit lhs sites)
      | .startTask _ _ args => for arg in args do sites ← visit arg sites
      | .conditional _ clauses _ no | .guardElse _ clauses no =>
        let mut inner := locals
        for clause in clauses do
          let value := match clause with | .test value | .bind _ _ value => value
          sites ← term inner value sites
          let (next,_,_) ← checkConditions owner exprFuel [clause] inner [] []
          inner := next
        if let .conditional _ _ yes _ := cmd then sites ← recur inner yes sites
        sites ← recur locals no sites
        if cmd matches .guardElse .. then locals := inner
      | .whileDo condition inner => sites ← recur locals inner (← visit condition sites)
      | .repeatDo inner | .cleanup inner => sites ← recur locals inner sites
      | .range name first last inner =>
        let ty ← rangeType owner exprFuel locals first last
        sites ← recur (⟨name.text,ty,false⟩ :: locals) inner (← visit last (← visit first sites))
      | .withTicket name issuer inner =>
        let ty ← infer owner locals exprFuel issuer none
        sites ← recur (⟨name.text,ty,false⟩ :: locals) inner (← visit issuer sites)
      | .inputs name record inner | .events name record inner =>
        let some decl := owner.lookup record.text | err record.pos "scope" "找不到类型"
        sites ← recur (⟨name.text,.named decl.identity,false⟩ :: locals) inner sites
      | .collectionEach pattern source inner =>
        let slots ← collectionSlots owner exprFuel locals pattern source
        sites ← recur (slots ++ locals) inner (← visit source sites)
      | .queryEach token pairs pattern terms inner =>
        let slots ← querySlots owner token pairs pattern terms
        sites ← recur (slots ++ locals) inner sites
      | .ret _ none | .suspend .. | .loopExit _ => pure ()
    return sites

private def callScope (owner : Module) (target callee : Signature) (selector : Token) (index : Option Nat) : Result (List Local) := do
  let some tokens := target.body | err selector.pos "selector-count" "无函数体可选调用"
  let fuel := tokens.length+1
  let (body,_) ← (commands owner.pkg target.vars).run ⟨tokens,target.name.pos⟩
  let sites ← blockSites owner callee fuel fuel (parameterScope target) body #[]
  let selected := match index with
    | some (number+1) => sites[number]?
    | some 0 => none
    | none => if sites.size == 1 then sites[0]? else none
  let some scope := selected | err selector.pos "selector-count" s!"调用选择器未恰好选中一处（候选 {sites.size} 处）"
  return scope

private structure MatchSite where
  subject : Ty
  rows : List (List Shape)

private def rootMatch (owner mod : Module) (target : Signature) (selector : Token) : Result MatchSite := do
  let some wanted := mod.lookup selector.text | err selector.pos "scope" "找不到匹配选择器的类型"
  let some tokens := target.body | err selector.pos "selector-count" "目标没有匹配节点"
  let fuel := tokens.length+1
  let (commands,_) ← (commands owner.pkg target.vars).run ⟨tokens,target.name.pos⟩
  let [command] := commands | pending selector.pos "尚未定位多语句中的匹配"
  let term ← match command with
    | .eval term | .ret _ (some term) => pure term
    | _ => pending selector.pos "尚未定位语句内的匹配"
  let .choose mark subject arms := term | pending selector.pos "尚未定位子表达式内的匹配"
  if (tokens.filter (fun token => token.tag == .word && token.text == "match")).length != 1 then pending selector.pos "尚未定位嵌套匹配"
  let ty ← infer owner (parameterScope target) fuel subject none
  unless mark.text == "match" && ty == .named wanted.identity do err selector.pos "selector-count" "没有匹配该类型的节点"
  let rows ← arms.mapM fun (pattern,_) => do pure [(← patternShape owner fuel pattern ty).1]
  return ⟨ty,rows⟩

private def checkAdvice (mod : Module) (params : List Param) (target : Signature) (ty : Ty) (host : List Local) (site : Option MatchSite) (advice : Advice) : Result Unit := do
  let op := advice.op
  let exits := !["before","after"].contains op.text
  if let some (pos,annotation) := advice.result then
    let resolved := mod.resolveType annotation
    validTy mod pos resolved
    unless resolved == ty do err pos "exact-type" "通知的返回类型必须与节点一致"
  let decl := {target with result := ty, allowReturn := exits}
  let mut locals := host.map fun slot => {slot with name := "host." ++ slot.name}
  if let some pattern := advice.pattern then
    let some matched := site | err op.pos "case-target" "case 只能加在匹配节点上"
    let extended := {mod with visible := mod.visible.map fun (name,decl) => (name,{decl with variants := decl.variants ++ decl.addedVariants})}
    let fuel := 4*(advice.body.length+advice.patternLength+matched.rows.length+1)
    let (shape,slots) ← patternShape extended fuel pattern matched.subject
    unless ← useful extended op.pos fuel matched.rows [shape] [matched.subject] do err op.pos "unreachable" "原有分支已经覆盖此模式"
    locals := slots ++ locals
  let inputs := if ["around","replace"].contains op.text then params.map (fun p => (p.ty,p.mode == .inout))
    else if op.text == "map" || (op.text == "after" && !advice.binders.isEmpty) then [(ty,false)] else []
  unless inputs.length == advice.binders.length do err op.pos "arity" "通知参数个数与节点接口不一致"
  for (name,(input,writable)) in advice.binders.zip inputs do
    if locals.any (·.name == name.text) then err name.pos "duplicate" "重复的通知参数"
    locals := ⟨name.text,input,writable⟩ :: locals
  let nextDecl := {decl with name := {op with text := "next"},kind := .function,params := params.map (fun p => {p with initial := none})}
  let scope := if op.text == "around" then {mod with visible := ("next",nextDecl) :: mod.visible} else mod
  let fuel := advice.body.length+1
  let (body,_) ← (commands mod.pkg target.vars).run ⟨advice.body,op.pos⟩
  let hint := if exits then some ty else none
  let (result,_) ← checkBlock scope decl fuel fuel body locals [] none hint
  if let some actual := result then discard <| requireType op.pos actual hint

def checkAdjustments (modules : List Module) (mod : Module) : List Issue := Id.run do
  let mut issues := []
  let mut names := []
  for patch in mod.adjustments do
    if names.contains patch.name.text then issues := ⟨patch.name.pos,"duplicate","重复的补丁名"⟩ :: issues
    names := patch.name.text :: names
    if let some target := mod.lookup patch.target.text then
      for (_,tokens) in patch.amounts do
        if let .ok amount := initializer target tokens then
          unless constantAmount mod (tokens.length+1) amount do
            issues := ⟨amount.atPos,"adjust-constant","修改的量必须是常量表达式"⟩ :: issues
    let result : Result Unit := do
      let some target := mod.lookup patch.target.text | err patch.target.pos "scope" "找不到补丁目标"
      if let some tokens := patch.condition then
        let term ← initializer target tokens
        boolCondition mod (tokens.length+1) [] term
      unless [Kind.function,.constant,.system,.task,.action].contains target.kind do pending patch.target.pos "尚未检查这类调整目标"
      let (ty,host,params) ← if let some (selector,index) := patch.callTarget then do
          let some owner := modules.find? (fun candidate => candidate.decls.any (·.identity == target.identity)) | err selector.pos "scope" "找不到宿主模块"
          let some callee := owner.lookup selector.text | err selector.pos "scope" "在宿主作用域找不到调用选择器的目标"
          if !callee.vars.isEmpty then pending selector.pos "尚未实例化调用选择器的泛型参数"
          pure (callee.result,← callScope owner target callee selector index,callee.params)
        else if let some label := patch.label then do
          let some owner := modules.find? (fun candidate => candidate.decls.any (·.identity == target.identity))
            | err label.pos "scope" "找不到目标所属模块"
          let (ty,scope) ← (adjustmentType owner target label patch.initSlot).mapError fun issue =>
            if owner.pkg == mod.pkg || issue.pos == label.pos then issue else
              {issue with pos := label.pos, msg := s!"无法确定宿主选择位置：{issue.msg}"}
          pure (ty,scope,[])
        else pure (target.result,parameterScope target,target.params)
      let site ← if let some selector := patch.matchTarget then do
          let some owner := modules.find? (fun candidate => candidate.decls.any (·.identity == target.identity)) | err selector.pos "scope" "找不到宿主模块"
          pure (some (← rootMatch owner mod target selector))
        else pure none
      let statement : Option Token := do
        let label ← patch.label
        if patch.initSlot then none else
          let tokens : List Token ← target.body
          let idx ← (tokens.zipIdx.find? fun entry => let (mark,index) := entry; mark.tag == .sym && mark.text == "#" &&
            tokens[index+1]?.any (·.text == label.text) && tokens[index+2]?.any (fun colon => colon.tag == .sym && colon.text == ":")).map Prod.snd
          ((tokens.drop (idx+3)).dropWhile (·.tag == .newline)).head?
      for advice in patch.advice do
        if let some head := statement then
          unless ["before","after","around","replace"].contains advice.op.text && advice.binders.isEmpty do
            err advice.op.pos "arity" "语句通知不收参数，也不映射结果"
          if ["let","var"].contains head.text && ["around","replace"].contains advice.op.text then
            let (commands,_) ← (commands mod.pkg target.vars).run ⟨advice.body,advice.op.pos⟩
            let mut nextCount := 0
            for cmd in commands do
              match cmd with
              | .eval (.call name []) => if name.text == "next" then nextCount := nextCount+1
              | _ => pending advice.op.pos "尚未证明此通知的所有正常路径均执行一次 next"
            unless nextCount == 1 do err advice.op.pos "binding-next" "绑定语句的每条正常路径必须执行一次 next"
        checkAdvice mod (if site.isSome then [] else params) target ty host site advice
      if !patch.amounts.isEmpty && !isNumber ty then err patch.target.pos "exact-type" "可交换修改需要数值结果"
      for (_,tokens) in patch.amounts do
        let amount ← initializer target tokens
        discard <| infer mod [] (tokens.length+1) amount (some ty)
    if let .error issue := result then issues := issue :: issues
  return issues.reverse

private def checkDecl (mod : Module) (decl : Signature) : Result Unit := do
  let mod := {mod with inGenerator := decl.kind == .generator}
  let mut anchors := []
  for tokens in decl.body.toList ++ decl.initial.toList ++ decl.params.filterMap (·.initial) do
    for (mark,name) in tokens.zip (tokens.drop 1) do
      if mark.tag == .sym && mark.text == "#" && name.tag == .word then
        if anchors.contains name.text then err name.pos "duplicate" "声明内的锚点名字重复"
        anchors := name.text :: anchors
  let mut locals := []
  validTy mod decl.name.pos decl.result
  if let some tokens := decl.initial then
    let value ← initializer decl tokens
    let target ← if let some (registry,_) := decl.entry then do
        let some target := lookup mod registry.text | err registry.pos "scope" "找不到注册表"
        unless target.kind == .registry do err registry.pos "exact-type" "登记目标必须是注册表"
        pure target.result
      else pure decl.result
    discard <| infer mod [] (tokens.length+1) value (some target)
  let mut fields := []
  for (name,ty) in decl.fields do
    if fields.contains name.text then err name.pos "duplicate" "重复的字段名"
    fields := name.text :: fields
    validTy mod name.pos ty
    if unique mod ty then err name.pos "unique-copy" "字段不能保存不可复制值"
    if let some tokens := decl.fieldDefaults.lookup name.text then
      let term ← initializer decl tokens
      discard <| infer mod [] (tokens.length+1) term (some ty)
  let mut tags := []
  for (tag, payload) in decl.variants do
    if tags.contains tag.text then err tag.pos "duplicate" "重复的变体名"
    tags := tag.text :: tags
    for ty in payload do
      validTy mod tag.pos ty
      if unique mod ty then err tag.pos "unique-copy" "变体负载不能保存不可复制值"
  for param in decl.params do
    if [Kind.task,.action].contains decl.kind && param.mode != .val then
      err param.name.pos "queue-owned" "任务与动作入队不能携带位置或所有权"
    validTy mod param.name.pos param.ty
    if let some tokens := param.initial then
      let (value,tailState) ← (expression (tokens.length+1) 0).run ⟨tokens,param.name.pos⟩
      unless tailState.rest.isEmpty do pending value.atPos "尚未检查默认值的表达式后缀"
      discard <| infer mod locals (tokens.length+1) value (some param.ty)
    if locals.any (·.name == param.name.text) then err param.name.pos "duplicate" "重复的参数名"
    locals := ⟨param.name.text,param.ty,param.mode == .inout⟩ :: locals
  let some tokens := decl.body | return ()
  let (body,_) ← (commands mod.pkg decl.vars).run ⟨tokens,decl.name.pos⟩
  let hint := if decl.result == unitTy then none else some decl.result
  let (result,_) ← checkBlock mod decl (tokens.length+1) (tokens.length+1) body locals [] none hint
  if let some ty := result then discard <| requireType decl.name.pos ty hint

private def siblingIssues (mod : Module) (decl : Signature) (first : Issue) : List Issue := Id.run do
  let some tokens := decl.body | return []
  if tokens.any (fun token => token.tag == .word && token.text == "move") then return []
  let .ok (body,_) := (commands mod.pkg decl.vars).run ⟨tokens,decl.name.pos⟩ | return []
  let size := tokens.length+1
  let mut found := false
  let mut issues := []
  for (cmd,index) in body.zipIdx do
    unless cmd.unmarked matches .assign .. | .eval .. | .inputs .. | .events .. | .queryEach .. | .emit .. | .startTask .. | .range .. do break
    let hint := if index+1 == body.length && decl.result != unitTy then some decl.result else none
    let scope := {mod with inGenerator := decl.kind == .generator}
    if let .error issue := checkBlock scope decl size size [cmd] (parameterScope decl) [] none hint then
      if found then issues := issue :: issues
      else found := issue.pos == first.pos && issue.rule == first.rule
  return issues.reverse

def checkModule (mod : Module) (prior : List Signature) : List Issue := Id.run do
  let mut issues := #[]
  let mut names := prior.map (·.name.text)
  for decl in mod.decls do
    if names.contains decl.name.text then issues := issues.push ⟨decl.name.pos,"duplicate","重复的声明名"⟩
    names := decl.name.text :: names
    if decl.body.isSome && unique mod decl.result then
      issues := issues.push ⟨decl.name.pos,"ticket-escape","不能从函数返回不可复制值"⟩
    if let some stage := decl.stage then
      unless (lookup mod stage.text).any (fun candidate => candidate.kind == .stage && candidate.dataStage == (decl.kind == .generator)) do
        issues := issues.push ⟨stage.pos,"missing-order","找不到所属阶段"⟩
    if let .error issue := checkDecl mod decl then
      issues := (issues.push issue) ++ (siblingIssues mod decl issue).toArray
  return issues.toList

end Front
