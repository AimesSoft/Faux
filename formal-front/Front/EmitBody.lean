import Front.Check
import Faux.Core.Numeric

namespace Front
open Faux.Core

private def compactDecimal (value : Lean.Json) : Lean.Json := Id.run do
  let .num number := value | return value
  let mut mantissa := number.mantissa
  let mut exponent := number.exponent
  for _ in [:number.exponent] do
    if mantissa % 10 != 0 then break
    mantissa := mantissa / 10
    exponent := exponent - 1
  return .num ⟨mantissa,exponent⟩

def decimalValue (tok : Token) (negative : Bool) : Except Issue Lean.Json := do
  let digits := String.ofList ((tok.text.replace "_" "").toList.takeWhile fun ch => ch.isDigit || ch == '.')
  let parts := digits.splitOn "."
  let frac := parts[1]?.getD ""
  let some mag := ((parts.headD "") ++ frac).toNat? | throw ⟨tok.pos,"syntax","无效的数值字面量"⟩
  return compactDecimal (.num ⟨if negative then -(Int.ofNat mag) else Int.ofNat mag,frac.length⟩)

namespace BodyEmit

private structure Builder where
  nodes : Array Node := #[]
  serial : Nat := 0
  slots : List (String × Slot) := []
  tokens : List Token := []
  returnType : Option Ty := none
  nextApi : Option Interface := none

private abbrev Build := StateT Builder (Except Issue)
private def unsupported (pos : Pos) (msg : String) : Build α := throw ⟨pos,"unsupported",msg⟩
private def unitTy := Ty.prim "unit"
private def boolTy := Ty.prim "bool"

private def push (mod : Module) (pos : Pos) (op : Op) (ty : Ty) (kids : List Node := [])
    (access : Access := .value) (tick : Option Tick := none) (label : Option String := none) : Build Node := do
  let state ← get
  let node := { key := label.getD s!"e{state.serial}", op, ty, access, tick,
                site := ⟨mod.pkg,mod.sourceFile,pos.line,pos.col⟩,
                edges := kids.map fun kid => ⟨kid.key, if kid.access == .value then .read else
                  if op == .load && ty == .app (.prim "optional") kid.ty then .probe else .forward⟩ : Node }
  set {state with serial := if label.isSome then state.serial else state.serial+1, nodes := state.nodes.push node}
  return node

private def fit (mod : Module) (pos : Pos) (node : Node) (want : Ty) : Build Node := do
  if node.ty == want then return node
  if want == .app (.prim "optional") node.ty then return ← push mod pos .lift want [node]
  unsupported pos "不能按目标类型发射此值"

private def inner : Ty → Ty
  | .app (.prim "optional") ty => ty
  | ty => ty

private def numeral (mod : Module) (pos : Pos) (tok : Token) (neg : Bool) (hint : Option Ty) : Build Node := do
  let ty ← ofExcept (number mod tok neg (hint.map inner))
  let raw ← ofExcept (decimalValue tok neg)
  let value ← ofExcept ((numericLiteral ty raw).mapError fun msg => ⟨tok.pos,"literal-range",msg⟩)
  if neg && raw == Lean.toJson (0 : Int) then
    if let some width := floatWidth ty then return ← push mod pos (.lit (writeBinaryFloat width (-0.0))) ty
  push mod pos (.lit (compactDecimal value)) ty

private def operators := [("+","add"),("-","sub"),("*","mul"),("/","div"),("%","rem"),
  ("==","eq"),("!=","ne"),("<","lt"),("<=","le"),(">","gt"),(">=","ge")]

private def afterToken (pos : Pos) (text : String) : Build Pos := do
  let rest := (← get).tokens.dropWhile (·.pos != pos)
  let some tok := rest[1]? | unsupported pos "缺少后缀位置"
  unless tok.text == text && tok.tag == .sym do unsupported pos "无法确定后缀位置"
  return tok.pos

private def beforeToken (pos : Pos) (text : String) : Build Pos := do
  let some tok := ((← get).tokens.takeWhile (·.pos != pos)).getLast? | unsupported pos "缺少起始 token"
  unless tok.text == text do unsupported pos "无法确定起始位置"
  return tok.pos

private def place (mod : Module) (lower : Term → Option Ty → Build Node) : Term → Build Node
  | .atom tok => do
    let some slot := (← get).slots.lookup tok.text | unsupported tok.pos "未知存储位置"
    push mod tok.pos (.localPos slot.key) slot.ty [] (if [.inout,.own].contains slot.mode then .write else .read)
  | .project base field => do
    let pos ← beforeToken field.pos "."
    if let .atom tok := base then
      if tok.text == "host" then
        let some slot := (← get).slots.lookup ("host." ++ field.text) | unsupported field.pos "找不到宿主捕获"
        return ← push mod pos (.localPos slot.key) slot.ty [] (if slot.mode == .inout then .write else .read)
      if tok.text == "world" then
        let some res := mod.lookup field.text | unsupported pos "未知资源"
        unless res.kind == .resource && [.sim,.view].contains mod.domain do unsupported pos "无法确定资源访问方式"
        return ← push mod pos (.resource res.identity) (.named res.identity) [] (if mod.domain == .sim then .write else .read)
    let parent ← place mod lower base
    let .named id := parent.ty | unsupported pos "尚未发射此字段类型"
    let some shape := mod.lookupId id | unsupported pos "未知字段所属类型"
    let some (_,ty) := shape.fields.find? (·.1.text == field.text) | unsupported pos "未知字段"
    push mod pos (.field field.text) ty [parent] parent.access
  | .index tok base key => do
    let parent ← place mod lower base
    let (element,keyTy) ← match parent.ty with
      | .app (.prim "array") ty | .app (.app (.prim "fixedArray") ty) _ => pure (ty,Ty.prim "i32")
      | .app (.app (.prim "map") ty) value => pure (value,ty)
      | _ => unsupported tok.pos "此位置不能按键访问"
    let index ← lower key (some keyTy)
    unless index.ty == keyTy do unsupported tok.pos "尚未转换此下标类型"
    push mod tok.pos .index element [parent,index] parent.access
  | .optional mark base => do
    unless mark.text == "!" do unsupported mark.pos "条件位置不能直接取址"
    let parent ← place mod lower base
    let .app (.prim "optional") ty := parent.ty | unsupported mark.pos "解包需要可选位置"
    push mod mark.pos .inside ty [parent] parent.access
  | expr => unsupported expr.atPos "尚未发射此存储位置"

private def firstPos : Term → Pos
  | .project base _ | .index _ base _ => firstPos base
  | expr => expr.atPos

private def rootedPlace (slots : List (String × Slot)) : Term → Bool
  | .atom name => ["world","host"].contains name.text || (slots.lookup name.text).isSome
  | .project base _ | .index _ base _ | .optional _ base => rootedPlace slots base
  | _ => false

private abbrev TypeEnv := List (String × Ty)

private def instanceTy (env : TypeEnv) : Ty → Option Ty
  | .var name => env.lookup name
  | .app head arg => return .app (← instanceTy env head) (← instanceTy env arg)
  | .args _ => none
  | other => some other

private def inferArgs (env : TypeEnv) (formal actual : Ty) : Option TypeEnv := do
  match formal with
  | .var name =>
    if let some known := env.lookup name then guard (known == actual); return env
    return (name,actual) :: env
  | .app head arg =>
    let .app actualHead actualArg := actual | none
    inferArgs (← inferArgs env head actualHead) arg actualArg
  | _ => guard (formal == actual); return env

private def armPattern (mod : Module) : Nat → MatchPattern → Ty → Build Pattern
  | 0,pat,_ => unsupported pat.atPos "模式过深"
  | fuel+1,pat,ty => do
    let children := fun (items : List MatchPattern) (types : List Ty) => do
      unless items.length == types.length do unsupported pat.atPos "模式分量数不符"
      (items.zip types).mapM fun (item,expected) => armPattern mod fuel item expected
    match pat with
    | .tuple tok items =>
      let some types := tupleElements ty | unsupported tok.pos "缺少元组模式的类型"
      return .tuple (← children items types)
    | .variant owner tag items =>
      let some decl := mod.lookup owner.text | unsupported owner.pos "未知模式类型"
      let some (_,types) := (decl.variants ++ decl.addedVariants).find? (·.1.text == tag.text) | unsupported tag.pos "未知模式变体"
      return .tag tag.text (← children items types)
    | .atom tok =>
      if tok.tag == .str then return .literal (.str tok.text)
      if tok.tag == .num then
        let digits := (tok.text.replace "_" "").toList.takeWhile Char.isDigit
        let some value := (String.ofList digits).toNat? | unsupported tok.pos "无效的整数模式"
        return .literal (Lean.toJson value)
      if tok.text == "_" then return .any
      if tok.text == "none" then return .literal .null
      if ["true","false"].contains tok.text then return .literal (.bool (tok.text == "true"))
      let slot : Slot := {key := s!"{tok.text}@{(← get).serial}",ty}
      modify fun st => {st with slots := (tok.text,slot) :: st.slots}
      return .bind slot.key

private def spawnTree (mod : Module) (pos : Pos) (values : List Node) : Build Node := do
  let entityTy := Ty.prim "entity"
  let fresh ← push mod pos .spawn entityTy [] .value (some .spawn)
  if values.isEmpty then return fresh
  let entity : Slot := {key := "new$" ++ fresh.key, ty := entityTy, mode := .val}
  let components := values.map fun value => ({key := "component$" ++ value.key, ty := value.ty, mode := .val} : Slot)
  let readSlot := fun (slot : Slot) => push mod pos (.local slot.key) slot.ty
  let installs ← components.mapM fun slot => do
    let .named id := slot.ty | unsupported pos "生成实体需要组件值"
    push mod pos (.install id) unitTy [← readSlot entity, ← readSlot slot]
  let sequence ← push mod pos .block entityTy (installs ++ [← readSlot entity])
  let allocated ← push mod pos (.bind entity) entityTy [fresh,sequence]
  (components.zip values).foldrM (fun (slot,value) body => push mod pos (.bind slot) entityTy [value,body]) allocated

private def term (mod : Module) : Nat → Term → Option Ty → Build Node
  | 0, expr, _ => unsupported expr.atPos "表达式过深"
  | fuel+1, expr, hint => do
    let recur := term mod fuel
    match expr with
    | .atom tok =>
      if tok.tag == .num then return ← numeral mod tok.pos tok false hint
      if tok.tag == .str then return ← push mod tok.pos (.lit (.str tok.text)) (.prim "text")
      if tok.text == "true" || tok.text == "false" then return ← push mod tok.pos (.lit (.bool (tok.text == "true"))) boolTy
      if tok.text == "none" then
        let some ty@(.app (.prim "optional") _) := hint | unsupported tok.pos "none 缺少可选类型"
        return ← push mod tok.pos (.construct "none" []) ty
      if let some slot := (← get).slots.lookup tok.text then return ← push mod tok.pos (.local slot.key) slot.ty
      if let some target := mod.lookup tok.text then
        if target.kind == .constant then return ← push mod tok.pos (.constant target.identity) target.result
      unsupported tok.pos "尚未发射此名字"
    | .negative op (.atom tok) =>
      if op.text == "-" && tok.tag == .num then return ← numeral mod op.pos tok true hint
      unsupported op.pos "尚未发射此一元运算"
    | .marked label value =>
      let root ← recur value hint
      if root.op matches .apply _ then
        return ← push mod label.pos .block root.ty [root] (label := some label.text)
      let state ← get
      unless root.key == s!"e{state.serial-1}" do unsupported label.pos "同一节点已有名字"
      let named := {root with key := label.text}
      set {state with nodes := state.nodes.pop.push named, serial := state.serial-1}
      return named
    | .valueBlock tok value =>
      let kids ← value.toList.mapM fun child => recur child hint
      return ← push mod tok.pos .block (kids.head?.map Node.ty |>.getD unitTy) kids
    | .escapeBlock op value =>
      if op.text == "return" then
        let some ty := (← get).returnType | unsupported op.pos "返回没有所属函数"
        let child ← match value with
          | some item => recur item (some ty)
          | none => push mod op.pos .block unitTy
        return ← push mod op.pos .ret ty [← fit mod op.pos child ty]
      return ← push mod op.pos (if op.text == "break" then .brk 0 else .cont 0) unitTy
    | .choose tok test arms =>
      if tok.text == "if" then
        let [(_,yes),(_,no)] := arms | unsupported tok.pos "条件表达式缺少分支"
        let pred ← recur test (some boolTy)
        let left ← recur yes hint
        let right ← recur no hint
        let ty := hint.getD left.ty
        let left ← fit mod yes.atPos left ty
        let right ← fit mod no.atPos right ty
        return ← push mod tok.pos .branch ty [pred,left,right]
      let subject ← recur test none
      let parent := (← get).slots
      let mut patterns := #[]
      let mut children := #[subject]
      let mut result := hint
      for (pat,value) in arms do
        patterns := patterns.push (← armPattern mod fuel pat subject.ty)
        let child ← recur value result
        let ty := result.getD child.ty
        children := children.push (← fit mod value.atPos child ty)
        result := some ty
        modify fun state => {state with slots := parent}
      let some ty := result | unsupported tok.pos "无法推断匹配结果类型"
      let miss ← push mod tok.pos .miss ty
      return ← push mod tok.pos (.matchOn patterns.toList) ty (children.push miss).toList
    | .registration registry key value =>
      let some target := mod.lookup registry.text | unsupported registry.pos "未知注册表"
      let index ← recur key (some (.prim "text"))
      let child ← fit mod value.atPos (← recur value (some target.result)) target.result
      return ← push mod registry.pos (.registerValue target.identity) (.app (.prim "Id") (.named target.identity)) [index,child]
    | .record tok fields =>
      let some shape := mod.lookup tok.text | unsupported tok.pos "未知结构类型"
      let kids ← fields.mapM fun (field,value) => do
        let some (_,ty) := shape.fields.find? (·.1.text == field.text) | unsupported field.pos "未知结构字段"
        fit mod value.atPos (← recur value (some ty)) ty
      return ← push mod tok.pos (.construct "record" (fields.map (·.1.text))) (.named shape.identity) kids
    | .aggregate tok true items =>
      let types := hint.map inner >>= tupleElements
      let kids ← items.zipIdx.mapM fun (item,index) => do
        let expected := types >>= (·[index]?)
        let value ← recur item expected
        if let some ty := expected then fit mod item.atPos value ty else pure value
      return ← push mod tok.pos (.construct "tuple" []) ((kids.map Node.ty).foldl Ty.app (.prim "tuple")) kids
    | .aggregate tok false items =>
      let mut elem := match hint.map inner with
        | some (.app (.prim "array") ty) | some (.app (.app (.prim "fixedArray") ty) _) => some ty
        | _ => none
      let mut kids := #[]
      for item in items do
        let value ← recur item elem
        let ty := elem.getD value.ty
        kids := kids.push (← fit mod item.atPos value ty)
        elem := some ty
      let some ty := elem | unsupported tok.pos "空数组缺少类型"
      let result := match hint.map inner with
        | some fixed@(.app (.app (.prim "fixedArray") _) _) => fixed
        | _ => .app (.prim "array") ty
      return ← push mod tok.pos (.construct "array" []) result kids.toList
    | .memberCall base tag args =>
      if let .atom owner := base then
        if let some shape := mod.lookup owner.text then
          if shape.kind == .variant then
            let some (_,types) := (shape.variants ++ shape.addedVariants).find? (·.1.text == tag.text) | unsupported tag.pos "未知变体"
            unless types.length == args.length do unsupported tag.pos "变体负载数量不符"
            let kids ← (args.zip types).mapM fun (value,ty) => do fit mod value.atPos (← recur value (some ty)) ty
            return ← push mod tag.pos (.construct "variant" [tag.text]) (.named shape.identity) kids
        if owner.text == "world" && tag.text == "snapshot" && args.isEmpty then
          return ← push mod tag.pos .snapshot (.named ⟨"std.shell","WorldSnapshot"⟩)
      if ["add","remove"].contains tag.text then
        let receiver ← recur base none
        if receiver.ty == .prim "entity" then
          let [arg] := args | unsupported tag.pos "需要一个组件实参"
          if tag.text == "add" then
            let value ← recur arg none
            let .named id := value.ty | unsupported arg.atPos "需要组件值"
            return ← push mod tag.pos (.install id) unitTy [receiver,value]
          let .atom name := arg | unsupported arg.atPos "需要组件名称"
          let some component := mod.lookup name.text | unsupported name.pos "找不到组件"
          return ← push mod tag.pos (.remove component.identity) unitTy [receiver]
      unsupported tag.pos "尚未发射此方法调用"
    | .project base field =>
      if let .atom owner := base then
        if let some shape := mod.lookup owner.text then
          if shape.kind == .registry && ((← get).slots.lookup owner.text).isNone then
            return ← push mod field.pos (.entryId shape.identity field.text) (.app (.prim "Id") (.named shape.identity))
          if shape.kind == .variant && (shape.variants ++ shape.addedVariants).any (fun (name,types) => name.text == field.text && types.isEmpty) then
            return ← push mod field.pos (.construct "variant" [field.text]) (.named shape.identity)
      if rootedPlace (← get).slots base then
        let addr ← place mod recur expr
        return ← push mod ⟨addr.site.line,addr.site.column⟩ .load addr.ty [addr]
      let value ← recur base none
      let .named id := value.ty | unsupported field.pos "需要结构值"
      let some shape := mod.lookupId id | unsupported field.pos "未知字段所属类型"
      let some (_,ty) := shape.fields.find? (·.1.text == field.text) | unsupported field.pos "未知字段"
      let pos ← beforeToken field.pos "."
      let slot : Slot := {key := "temp$" ++ value.key,ty := value.ty,mode := .val}
      let root ← push mod pos (.localPos slot.key) slot.ty [] .read
      let addr ← push mod pos (.field field.text) ty [root] .read
      let loaded ← push mod pos .load ty [addr]
      return ← push mod pos (.bind slot) ty [value,loaded]
    | .index tok base key =>
      if let .atom name := base then
        if ((← get).slots.lookup name.text).isNone then
          if let some registry := mod.lookup name.text then
            if registry.kind == .registry then
              let index ← recur key (some (.app (.prim "Id") (.named registry.identity)))
              let name ← push mod tok.pos .entryName (.prim "text") [index]
              return ← push mod tok.pos (.registryGet registry.identity) registry.result [name]
      let addr ← place mod recur expr
      return ← push mod tok.pos .load addr.ty [addr]
    | .optional mark base =>
      if mark.text == "!" then
        let addr ← place mod recur expr
        return ← push mod mark.pos .load addr.ty [addr]
      let addr ← place mod recur base
      let innerAddr ← match addr.ty with
        | .app (.prim "optional") ty => push mod mark.pos .inside ty [addr] addr.access
        | _ => pure addr
      return ← push mod mark.pos .load (.app (.prim "optional") innerAddr.ty) [innerAddr]
    | .binary op left right =>
      if op.text == "??" then
        let option ← recur left none
        let .app (.prim "optional") ty := option.ty | unsupported op.pos "合并操作需要可选值"
        let key := s!"some${option.key}"
        let present ← push mod op.pos (.local key) ty
        let absent ← fit mod op.pos (← recur right (some ty)) ty
        return ← push mod op.pos (.conditions [.present (.bind key)]) ty [option,present,absent]
      let logical := ["and","or"].contains op.text
      let cmp := ["==","!=","<","<=",">",">="].contains op.text
      let slots := (← get).slots
      let rightHint := (match right with | .atom tok => slots.lookup tok.text | _ => none).map Slot.ty
      let lhs ← recur left (if logical then some boolTy else if cmp then rightHint else (hint.map inner) <|> rightHint)
      let rhs ← recur right (some lhs.ty)
      unless lhs.ty == rhs.ty do unsupported op.pos "二元操作数类型不一致"
      if logical then
        unless lhs.ty == boolTy do unsupported op.pos "逻辑运算需要 bool"
        let lit ← push mod op.pos (.lit (.bool (op.text == "or"))) boolTy
        return ← push mod op.pos .branch boolTy (if op.text == "or" then [lhs,lit,rhs] else [lhs,rhs,lit])
      let some name := operators.lookup op.text | unsupported op.pos "尚未发射此二元运算"
      let ty := if cmp then boolTy else lhs.ty
      unless numericSignature name lhs.ty rhs.ty ty do unsupported op.pos "核心形不支持此运算类型"
      return ← push mod op.pos (.binary name) ty [lhs,rhs]
    | .call name args =>
      if name.text == "next" then
        if let some api := (← get).nextApi then
          let pos ← afterToken name.pos "("
          let params : List Param := api.params.map fun slot =>
            ⟨{name with text := slot.key},slot.ty,slot.mode,some []⟩
          let bound ← ofExcept (argumentSlots pos params args)
          let kids ← bound.supplied.mapM fun (arg,param) => do
            if param.mode == .val then fit mod arg.atPos (← recur arg (some param.ty)) param.ty else
              let .borrow _ source := arg | unsupported arg.atPos "缺少位置实参"
              place mod recur source
          let node ← push mod pos (.next (bound.supplied.map (·.2.name.text))) api.result kids .value (some .next)
          let edges := (node.edges.zip bound.supplied).map fun (edge,(_,param)) =>
            if param.mode == .own then {edge with use := .consume} else edge
          let node := {node with edges}
          modify fun state => {state with nodes := state.nodes.pop.push node}
          return node
      let some target := mod.lookup name.text | do
        let pos ← afterToken name.pos "("
        if name.text == "spawn" then return ← spawnTree mod pos (← args.mapM (recur · none))
        if let [arg] := args then
          if name.text == "destroy" then return ← push mod pos .destroy unitTy [← recur arg (some (.prim "entity"))]
          if isNumeric (.prim name.text) then return ← push mod pos .convert (.prim name.text) [← recur arg none]
        unsupported name.pos "尚未发射此调用"
      unless target.kind == .function do unsupported name.pos "尚未发射此类调用"
      let pos ← afterToken name.pos "("
      let bound ← ofExcept (argumentSlots pos target.params args)
      let mut kids := #[]
      let mut env : TypeEnv := []
      for (arg,param) in bound.supplied do
        let known := instanceTy env param.ty
        let value ← if param.mode == .val then recur arg known else do
          let .borrow _ source := arg | unsupported arg.atPos "缺少位置实参"
          place mod recur source
        if let some ty := known then
          if param.mode != .val && ty != value.ty then unsupported arg.atPos "位置形参必须类型一致"
          kids := kids.push (← fit mod arg.atPos value ty)
        else
          let some inferred := inferArgs env param.ty value.ty | unsupported arg.atPos "无法实例化值形参"
          env := inferred
          kids := kids.push value
      let some types := target.vars.mapM (fun key => env.lookup key) | unsupported pos "缺少泛型实参类型"
      let some result := instanceTy env target.result | unsupported pos "缺少泛型结果类型"
      let some slots := target.params.mapM (fun (param : Param) => do return (⟨param.name.text,← instanceTy env param.ty,param.mode⟩ : ArgSlot Ty))
        | unsupported pos "缺少参数槽类型"
      let plan : Plan := {target := target.identity, types, slots := target.params.map fun param =>
        (param.name.text, ((bound.supplied.findIdx? (·.2.name.text == param.name.text)).map Origin.arg).getD .defaultValue)}
      let argv ← push mod pos (.arguments plan) (.args slots) kids.toList
      let edges := (argv.edges.zip bound.supplied).map fun (edge,(_,param)) => if param.mode == .own then {edge with use := .consume} else edge
      let argv := {argv with edges}
      modify fun state => {state with nodes := state.nodes.pop.push argv}
      return ← push mod pos (.apply plan) result [argv] .value (some .call)
    | _ => unsupported expr.atPos "尚未发射此表达式"

private def assign (mod : Module) (lower : Term → Option Ty → Build Node) (lhs : Term) (op : Token) (rhs : Term) : Build Node := do
  if op.text == "=" then
    if let .index tok base key := lhs then
      let parent ← place mod lower base
      unless parent.access == .write do unsupported op.pos "赋值目标不可写"
      let (keyTy,element,upsert) ← match parent.ty with
        | .app (.app (.prim "map") keyTy) ty => pure (keyTy,ty,true)
        | .app (.prim "array") ty | .app (.app (.prim "fixedArray") ty) _ => pure (Ty.prim "i32",ty,false)
        | _ => unsupported tok.pos "此位置不支持下标写入"
      let index ← lower key (some keyTy)
      unless index.ty == keyTy do unsupported tok.pos "下标类型不符"
      let pos := firstPos lhs
      if upsert then
        let value ← fit mod pos (← lower rhs (some element)) element
        return ← push mod pos .insert unitTy [parent,index,value]
      let dest ← push mod tok.pos .index element [parent,index] parent.access
      let value ← fit mod pos (← lower rhs (some element)) element
      return ← push mod pos .store unitTy [dest,value]
  let addr ← place mod lower lhs
  unless addr.access == .write do unsupported op.pos "赋值目标不可写"
  let pos := firstPos lhs
  if op.text == "=" then
    let value ← fit mod pos (← lower rhs (some addr.ty)) addr.ty
    return ← push mod pos .store unitTy [addr,value]
  let some name := operators.lookup ((op.text.dropEnd 1).toString) | unsupported op.pos "尚未发射此复合赋值"
  let slot : Slot := {key := s!"dst${(← get).serial}", ty := addr.ty, mode := .inout}
  let dest ← push mod pos (.localPos slot.key) slot.ty [] .write
  let old ← push mod pos (.local slot.key) slot.ty
  let value ← lower rhs (some slot.ty)
  unless numericSignature name old.ty value.ty slot.ty do unsupported op.pos "不支持此类型的复合赋值"
  let sum ← push mod pos (.binary name) slot.ty [old,value]
  let store ← push mod pos .store unitTy [dest,sum]
  push mod pos (.alias slot) unitTy [addr,store]

private def elseStart (tokens : List Token) (tok : Token) : Option Token := Id.run do
  let afterIf := (tokens.dropWhile (·.pos != tok.pos)).drop 1
  let branch := afterIf.dropWhile (fun t => !(t.tag == .sym && t.text == "{"))
  let mut depth := 0
  for (token,index) in branch.zipIdx do
    if token.tag == .sym && token.text == "{" then depth := depth+1
    if token.tag == .sym && token.text == "}" then
      depth := depth-1
      if depth == 0 then
        let rest := (branch.drop (index+1)).dropWhile (·.tag == .newline)
        if rest.head?.any (fun t => t.tag == .word && t.text == "else") then
          return ((rest.drop 1).dropWhile (·.tag == .newline)).head?
        return none
  return none

private def cursorLoop (mod : Module) (pos : Pos) (source : CursorSource)
    (pattern : Pattern) (locals : List (String × Slot)) (body : Build Node) (operands : List Node := []) : Build Node := do
  let cursorTy := Ty.prim "cursor"
  let opened ← push mod pos (.openCursor source) cursorTy operands
  let cursor : Slot := {key := s!"cursor${opened.key}", ty := cursorTy, mode := .val}
  let read ← push mod pos (.local cursor.key) cursorTy
  let parent := (← get).slots
  modify fun state => {state with slots := locals ++ parent}
  let child ← body
  modify fun state => {state with slots := parent}
  let doneNode ← push mod pos (.brk 0) unitTy
  let step ← push mod pos (.advanceRow pattern (locals.map Prod.snd)) unitTy [read,child,doneNode]
  let loopNode ← push mod pos .loop unitTy [step] .value (some .back)
  push mod pos (.bind cursor) unitTy [opened,loopNode]

private def clauseNodes (mod : Module) (size : Nat) (clauses : List Front.Condition) : Build (List Faux.Core.Condition × List Node) := do
  let mut checks := #[]
  let mut operands := #[]
  for clause in clauses do
    match clause with
    | .test expr =>
      operands := operands.push (← fit mod expr.atPos (← term mod size expr (some boolTy)) boolTy)
      checks := checks.push .test
    | .bind name alias expr =>
      let child ← if alias then place mod (term mod size) expr else term mod size expr none
      let ty ← if alias then pure child.ty else match child.ty with
        | .app (.prim "optional") element => pure element
        | _ => unsupported name.pos "条件绑定需要可选值"
      let slot : Slot := {key := s!"{name.text}@{(← get).serial}", ty, mode := if !alias then .val else if child.access == .write then .inout else .ref}
      checks := checks.push (if alias then .probe slot else .present (.bind slot.key))
      operands := operands.push child
      modify fun state => {state with slots := (name.text,slot) :: state.slots}
  return (checks.toList,operands.toList)

private def block (mod : Module) (decl : Signature) (size : Nat) (cmds : List Command) (pos : Pos) (result : Ty) : Nat → Build Node
  | 0 => unsupported pos "函数体过深"
  | fuel+1 => do
  let mut kids := #[]
  let lower := term mod size
  for (cmd,index) in cmds.zipIdx do
    let label := match cmd with | .anchored name _ => some name | _ => none
    let cmd := cmd.unmarked
    if let .guardElse tok clauses failed := cmd then
      let parent := (← get).slots
      let (checks,operands) ← clauseNodes mod size clauses
      let passed ← block mod decl size (cmds.drop (index+1)) tok.pos result fuel
      modify fun state => {state with slots := parent}
      let exited ← block mod decl size failed tok.pos result fuel
      kids := kids.push (← push mod tok.pos (.conditions checks) result (operands ++ [passed,exited]))
      break
    if let .alias name source := cmd then
      if let some mark := label then unsupported mark.pos "尚未发射带别名的语句标记"
      let start ← beforeToken name.pos "alias"
      let addr ← place mod lower source
      let parent ← get
      let slot : Slot := {key := s!"{name.text}@{parent.serial}",ty := addr.ty,mode := if addr.access == .write then .inout else .ref}
      modify fun st => {st with slots := (name.text,slot) :: st.slots}
      let tail ← block mod decl size (cmds.drop (index+1)) start result fuel
      modify fun st => {st with slots := parent.slots}
      kids := kids.push (← push mod start (.alias slot) result [addr,tail])
      break
    if let .bind (.atom name) writable annotation init := cmd then
      if let some mark := label then unsupported mark.pos "尚未发射带绑定的语句标记"
      unless name.tag == .word && !["_","true","false","none"].contains name.text do unsupported name.pos "尚未发射此绑定模式"
      let atBind ← beforeToken name.pos (if writable then "var" else "let")
      let hint := annotation.map mod.resolveType
      let value ← lower init hint
      let ty := hint.getD value.ty
      let child ← fit mod atBind value ty
      let child ← if child.op matches .apply _ then push mod init.atPos .block ty [child] else pure child
      let state ← get
      let slot : Slot := {key := s!"{name.text}@{state.serial}",ty,mode := if writable then .inout else .val}
      modify fun st => {st with slots := (name.text,slot) :: st.slots}
      let tail ← block mod decl size (cmds.drop (index+1)) atBind result fuel
      modify fun st => {st with slots := state.slots}
      kids := kids.push (← push mod atBind (.bind slot) result [child,tail])
      break
    let node ← match cmd with
      | .eval expr => lower expr (if index+1 == cmds.length && result != unitTy then some result else none)
      | .ret tok value => do
        let returned := mod.resolveType decl.result
        let child ← match value with
          | some expr => lower expr (some returned)
          | none => push mod tok.pos .block unitTy
        push mod tok.pos .ret returned [← fit mod tok.pos child returned]
      | .suspend tok mark => push mod tok.pos .yield unitTy (label := mark.map Token.text)
      | .register tok registry key value => do
        let registered ← lower (.registration registry key value) none
        let doneNode ← push mod tok.pos .block unitTy
        push mod tok.pos .block unitTy [registered,doneNode]
      | .emit tok expr => do push mod tok.pos .emit unitTy [← lower expr none]
      | .assign lhs op rhs => assign mod lower lhs op rhs
      | .loopExit tok => push mod tok.pos (if tok.text == "break" then .brk 0 else .cont 0) unitTy
      | .repeatDo cmds => do
        let child ← block mod decl size cmds pos unitTy fuel
        push mod pos .loop unitTy [child] .value (some .back)
      | .range name first last cmds => do
        let start ← beforeToken name.pos "for"
        let state ← get
        let locals := state.slots.map fun (key,slot) => (⟨key,slot.ty,slot.mode == .inout⟩ : Local)
        let ty ← ofExcept (rangeType mod size locals first last)
        let low ← lower first (some ty)
        let high ← lower last (some ty)
        let cursor : Slot := {key := s!"range${state.serial}", ty, mode := .inout}
        let endSlot : Slot := {key := s!"limit${state.serial}", ty}
        let item : Slot := {key := s!"{name.text}@{state.serial}", ty}
        let index ← push mod start (.local cursor.key) ty
        let limit ← push mod start (.local endSlot.key) ty
        let more ← push mod start (.binary "lt") boolTy [index,limit]
        let current ← push mod start (.local cursor.key) ty
        let addr ← push mod start (.localPos cursor.key) ty [] .write
        let old ← push mod start (.local cursor.key) ty
        let one ← push mod start (.lit (Lean.toJson (1 : Nat))) ty
        let next ← push mod start (.binary "add") ty [old,one]
        let advance ← push mod start .store unitTy [addr,next]
        modify fun st => {st with slots := (name.text,item)::state.slots}
        let body ← block mod decl size cmds start unitTy fuel
        modify fun st => {st with slots := state.slots}
        let iteration ← push mod start .block unitTy [advance,body]
        let step ← push mod start (.bind item) unitTy [current,iteration]
        let stop ← push mod start (.brk 0) unitTy
        let branch ← push mod start .branch unitTy [more,step,stop]
        let loopNode ← push mod start .loop unitTy [branch] .value (some .back)
        let bounded ← push mod start (.bind endSlot) unitTy [high,loopNode]
        push mod start (.bind cursor) unitTy [low,bounded]
      | .events name event cmds => do
        let start ← beforeToken name.pos "for"
        let some shape := mod.lookup event.text | unsupported event.pos "未知事件类型"
        let ty := Ty.named shape.identity
        let visible ← push mod event.pos (.events shape.identity) (.app (.prim "array") ty)
        let slot : Slot := {key := s!"{name.text}@{(← get).serial}", ty, mode := .val}
        cursorLoop mod start .sequence (.bind slot.key) [(name.text,slot)] (block mod decl size cmds start unitTy fuel) [visible]
      | .inputs name record cmds => do
        let start ← beforeToken name.pos "for"
        let some shape := mod.lookup record.text | unsupported record.pos "未知输入类型"
        let row : Slot := {key := s!"{name.text}@{(← get).serial}", ty := .named shape.identity, mode := .ref}
        cursorLoop mod start (.inputs shape.identity) (.bind row.key) [(name.text,row)] (block mod decl size cmds start unitTy fuel)
      | .queryEach tok depth (.tuple pat fields) terms cmds => do
        let start ← beforeToken pat.pos "for"
        let mut queries := #[]
        let mut row : Array (Ty × Mode) := #[(.prim "entity",.val)]
        for (name,access) in terms do
          let some component := mod.lookup name.text | unsupported name.pos "未知组件类型"
          let ty := Ty.named component.identity
          let q ← match access with
            | "exclude" => pure QueryTerm.without
            | "write" => pure .write | "read" => pure .read | "optional" => pure .optional
            | _ => unsupported name.pos "未知查询方式"
          queries := queries.push (component.identity,q)
          if q != .without then row := row.push (if q == .optional then (.app (.prim "optional") ty,.val) else (ty,if q == .write then .inout else .ref))
        let groups ← match depth,fields with
          | 0,_ => pure [fields]
          | 1,[.tuple _ left,.tuple _ right] => pure [left,right]
          | _,_ => unsupported tok.pos "尚未发射此配对查询模式"
        let mut locals := #[]
        let mut patterns := #[]
        for group in groups do
          unless group.length == row.size do unsupported tok.pos "查询绑定与行不符"
          let mut pats := #[]
          for (field,(ty,mode)) in group.zip row.toList do
            let .atom name := field | unsupported field.atPos "尚未发射嵌套查询模式"
            if name.text == "_" then pats := pats.push Pattern.any else
              let slot : Slot := {key := s!"{name.text}@{(← get).serial}",ty,mode}
              pats := pats.push (.bind slot.key)
              locals := locals.push (name.text,slot)
          patterns := patterns.push (Pattern.tuple pats.toList)
        let pattern := if depth == 0 then patterns[0]! else Pattern.tuple patterns.toList
        cursorLoop mod start (.rows queries.toList (depth == 1)) pattern locals.toList (block mod decl size cmds start unitTy fuel)
      | .startTask tok name args => do
        let some task := mod.lookup name.text | unsupported name.pos "未知任务"
        unless task.vars.isEmpty && task.params.all (·.mode == .val) do unsupported tok.pos "尚未发射泛型任务实参"
        let bound ← ofExcept (argumentSlots tok.pos task.params args)
        let values ← bound.supplied.mapM fun (arg,param) => do fit mod arg.atPos (← lower arg (some param.ty)) param.ty
        let slots := task.params.map fun param => (param.name.text,((bound.supplied.findIdx? (·.2.name.text == param.name.text)).map Origin.arg).getD .defaultValue)
        let plan : Plan := {target := task.identity, slots}
        let argv ← push mod tok.pos (.arguments plan) (.args (task.params.map fun p => ⟨p.name.text,p.ty,p.mode⟩)) values
        push mod tok.pos (.start plan) unitTy [argv] .value (some .start)
      | .conditional tok clauses yes no => do
        let parent := (← get).slots
        let (checks,tests) ← clauseNodes mod size clauses
        let branchTy := if index+1 == cmds.length then result else unitTy
        let yesNode ← block mod decl size yes tok.pos branchTy fuel
        modify fun state => {state with slots := parent}
        let start := elseStart (← get).tokens tok
        if start.isNone && !no.isEmpty then unsupported tok.pos "缺少 else 块位置"
        let noNode ← block mod decl size no ((start.map Token.pos).getD tok.pos) branchTy fuel
        push mod tok.pos (.conditions checks) branchTy (tests ++ [yesNode,noNode])
      | _ => unsupported pos "尚未发射此语句"
    let node ← if let some mark := label then do
        unless node.ty == unitTy do unsupported mark.pos "尚未发射带结果的语句标记"
        push mod mark.pos (.mark mark.text) unitTy [node] (label := some mark.text)
      else pure node
    kids := kids.push node
  if let some last := kids.back? then
    if result == unitTy && last.ty != unitTy then kids := kids.push (← push mod pos .block unitTy)
    else kids := kids.pop.push (← fit mod pos last result)
  else if result != unitTy then unsupported pos "非 unit 函数体缺少值"
  push mod pos .block result kids.toList

private def body (mod : Module) (decl : Signature) (tokens : List Token) : Build Body := do
  modify fun st => {st with tokens,returnType := some (mod.resolveType decl.result)}
  let (cmds,cursor) ← ofExcept <| (commands mod.pkg decl.vars).run ⟨tokens,decl.start⟩
  unless cursor.rest.isEmpty do unsupported decl.start "函数体还有未读的 token"
  let root ← block mod decl (tokens.length+1) cmds decl.start (mod.resolveType decl.result) (tokens.length+1)
  return ⟨(← get).nodes.toList,root.key⟩

def run (mod : Module) (decl : Signature) : Build (Option Body × List Node × List Slot) := do
  let slotOf := fun (param : Param) => ({key := param.name.text, ty := mod.resolveType param.ty, mode := param.mode} : Slot)
  modify fun st => {st with slots := decl.params.map fun param => (param.name.text,slotOf param)}
  let main ← decl.body.mapM (body mod decl)
  modify fun st => {st with nodes := #[], slots := [], tokens := [], returnType := none}
  let mut params := #[]
  for param in decl.params do
    let mut slot := slotOf param
    let ty := slot.ty
    if let some tokens := param.initial then
      modify fun st => {st with tokens}
      let expr ← ofExcept (initializer decl tokens)
      let value ← term mod (tokens.length+1) expr (some ty)
      slot := {slot with defaultRoot := some (← fit mod expr.atPos value ty).key}
    params := params.push slot
    modify fun st => {st with slots := (param.name.text,slot) :: st.slots}
  return (main, (← get).nodes.toList, params.toList)

end BodyEmit

def emitNoticeBody (mod : Module) (decl : Signature) (tokens : List Token)
    (bindings : List (String × Faux.Core.Slot)) (nextApi : Option Interface) : Except Issue Faux.Core.Body :=
  (BodyEmit.body mod decl tokens).run' {slots := bindings,nextApi}

def emitValueTree (mod : Module) (decl : Signature) (tokens : List Token) (ty : Ty)
    (locals : List Faux.Core.Slot := []) : Except Issue (Faux.Core.Body × Nat) := do
  let expr ← initializer decl tokens
  let target := mod.resolveType ty
  let build : BodyEmit.Build (Body × Nat) := do
    let node ← BodyEmit.term mod (tokens.length+1) expr (some target)
    let root ← BodyEmit.fit mod expr.atPos node target
    return (⟨(← get).nodes.toList,root.key⟩,(← get).serial)
  build.run' {tokens,slots := locals.map fun slot => (slot.key,slot)}

def emitTrees (mod : Module) (decl : Signature) : Except Issue (Option Faux.Core.Body × List Faux.Core.Node × List Faux.Core.Slot) :=
  (BodyEmit.run mod decl).run' {}

end Front
