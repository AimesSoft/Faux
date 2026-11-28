import Front.Effects

namespace Front
open Lean Faux.Core

private def unsupportedAt (pos : Pos) (reason : String) : Except Issue α :=
  throw ⟨pos,"unsupported",reason⟩

private def tupleArgs : Ty → Option (List Ty)
  | .prim "tuple" => some []
  | .app head item => (tupleArgs head).map (· ++ [item])
  | _ => none

def literalValue (mod : Module) (decl : Signature) : Nat → Term → Ty → Except Issue Json
  | 0,term,_ => unsupportedAt term.atPos "初值依赖没有结束"
  | fuel+1,term,ty => do
    let recur := literalValue mod decl fuel
    match term with
    | .marked _ value | .valueBlock _ (some value) => recur value ty
    | .negative token value =>
      let encoded ← recur value ty
      match encoded with
      | .num n => return .num {n with mantissa := -n.mantissa}
      | .bool b => if token.text == "not" then return .bool (!b) else unsupportedAt token.pos "不支持此初值运算"
      | _ => unsupportedAt token.pos "不支持此初值运算"
    | .atom tok =>
      if tok.tag == .str then return .str tok.text
      if tok.tag == .num then
        let digits := String.ofList <| (tok.text.replace "_" "").toList.takeWhile fun ch => ch.isDigit || ch == '.'
        if ty == .prim "fix" then
          let parts := digits.splitOn "."
          let frac := parts[1]?.getD ""
          let some value := ((parts.headD "") ++ frac).toNat? | unsupportedAt tok.pos "无效的定点初值"
          let scale := 10^frac.length
          let ticks : Nat := (2*value*2^32 + scale)/(2*scale)
          return .num ⟨ticks*5^32,32⟩
        if ty == .prim "f32" || ty == .prim "f64" then unsupportedAt tok.pos "尚未编码浮点初值"
        let some value := digits.toNat? | unsupportedAt tok.pos "无效的整数初值"
        return toJson value
      if tok.text == "true" || tok.text == "false" then return .bool (tok.text == "true")
      if tok.text == "none" then return .null
      unsupportedAt tok.pos "尚未求此名称的常量初值"
    | .record name fields =>
      let some record := mod.lookup name.text | unsupportedAt name.pos "找不到初值所属结构"
      let values ← record.fields.mapM fun (field,fieldTy) => do
        if let some (_,value) := fields.find? (fun pair => pair.1.text == field.text) then
          return (field.text,← recur value fieldTy)
        let some tokens := record.fieldDefaults.lookup field.text | unsupportedAt field.pos "初值缺少字段"
        return (field.text, ← recur (← initializer record tokens) fieldTy)
      return Json.mkObj values
    | .aggregate token tuple items =>
      let types ← if tuple then
          match tupleArgs ty with | some types => pure types | none => unsupportedAt token.pos "元组初值缺少类型"
        else match ty with
          | .app (.prim "array") elem | .app (.app (.prim "fixedArray") elem) _ => pure (List.replicate items.length elem)
          | _ => unsupportedAt token.pos "集合初值缺少类型"
      unless types.length == items.length do unsupportedAt token.pos "初值项数不一致"
      return toJson (← (items.zip types).mapM fun (value,itemTy) => recur value itemTy)
    | _ => unsupportedAt term.atPos "尚未编码此初值表达式"

private def zeroValue (mod : Module) (pos : Pos) : Nat → Ty → Except Issue Json
  | 0,_ => unsupportedAt pos "缺省初值依赖没有结束"
  | fuel+1,ty => do
    let recur := zeroValue mod pos fuel
    if let some types := tupleArgs ty then return toJson (← types.mapM recur)
    match ty with
    | .prim "unit" | .app (.prim "optional") _ => return .null
    | .prim "bool" => return .bool false
    | .prim "text" => return .str ""
    | .app (.prim "array") _ | .app (.prim "set") _ | .app (.app (.prim "map") _) _
    | .app (.app (.prim "orderedMap") _) _ => return .arr #[]
    | .app (.app (.prim "fixedArray") elem) (.prim length) =>
      let some count := length.toNat? | unsupportedAt pos "定长数组缺少长度"
      return toJson (List.replicate count (← recur elem))
    | .app (.prim "Id") _ | .app (.prim "Wrap") _ | .app (.prim "Sat") _ => return toJson 0
    | .prim name =>
      if ["i8","i16","i32","i64","u8","u16","u32","u64","f32","f64","fix","entity"].contains name then return toJson 0
      unsupportedAt pos "此类型没有缺省初值"
    | .named id =>
      let some record := mod.lookupId id | unsupportedAt pos "找不到初值类型"
      if record.kind == .variant then
        let some (name,payload) := record.variants.head? | unsupportedAt pos "空枚举没有初值"
        return Json.mkObj [("tag",.str name.text),("args",toJson (← payload.mapM recur))]
      return Json.mkObj (← record.fields.mapM fun (field,fieldTy) => do return (field.text,← recur fieldTy))
    | _ => unsupportedAt pos "此类型没有缺省初值"

abbrev TreeEmitter := Module → Signature → Except Issue (Option Body × List Node × List Slot)

def emitDecl (trees : TreeEmitter) (mod : Module) (decl : Signature) (effects : Effects)
    (after : List Faux.Core.Id) : Except Issue Decl := do
  if decl.kind == .entry then unsupportedAt decl.name.pos "尚未编码静态登记树"
  let (body,defaultNodes,params) ← trees mod decl
  let fuel := 1 + mod.tokenCount + mod.visible.length
  let initialOf := fun tokens ty => do
    let term ← initializer decl tokens
    let value ← literalValue mod decl fuel term ty
    return Initial.mk value
  let fields ← decl.fields.mapM fun (field,ty) => do
    let initial ← (decl.fieldDefaults.lookup field.text).mapM (initialOf · ty)
    return ({name := field.text, ty, initial} : Member)
  let variants := decl.variants.map fun (tag,payload) =>
    let ty := match payload with | [] => Ty.prim "unit" | [one] => one | many => many.foldl Ty.app (.prim "tuple")
    ({name := tag.text, ty} : Member)
  let initial ← if decl.kind == .resource then do
      let entries ← fields.mapM fun field => do
        let value ← match field.initial with | some given => pure given.value | none => zeroValue mod decl.name.pos fuel field.ty
        return (field.name,value)
      pure (some ⟨Json.mkObj entries⟩)
    else decl.initial.mapM (initialOf · decl.result)
  let result := if [Kind.record,.component,.resource,.uniqueRecord,.variant].contains decl.kind then Ty.named decl.identity else decl.result
  let stage ← decl.stage.mapM fun tok => do
    let some stage := mod.lookup tok.text | unsupportedAt tok.pos "找不到制品的所属阶段"
    return stage.identity
  return {id := decl.identity, kind := decl.kind, generics := decl.vars, api := {params,result}, members := fields ++ variants,
          initial, body, defaultNodes, effects, stage, after, nosuspend := decl.noSuspend}

end Front
