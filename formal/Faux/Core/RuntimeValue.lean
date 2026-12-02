import Faux.Core.Places
import Faux.Core.VerifyBase

namespace Faux.Core
open Lean

inductive Datum where
  | val (data : Val) | loc (place : Loc) | args (items : List (String × Datum))
  deriving Inhabited

abbrev Env := List (String × Datum)

def VariantFallback.bindPayload (tree : VariantFallback) (parts : List Val) : Env :=
  (tree.payload.zip parts).filterMap fun (slot,part) => slot.map (fun spec => (spec.key,.val part))
def Datum.value : Datum → Check Val
  | .val data => return data | _ => throw "需要一个值"
def Datum.place : Datum → Check Loc
  | .loc place => return place | _ => throw "需要一个位置"
def Datum.bundle : Datum → Check Env
  | .args items => return items | _ => throw "需要实参包"

def scalar (value : Val) : Check Nat := do
  let some (.basic number) := header value [] | throw "需要标量"
  return number

def intVal (number : Int) := basic (match number with | .ofNat n => n*2 | .negSucc n => n*2+1)
def intOf (value : Val) : Check Int := do
  let code ← scalar value
  return if code % 2 == 0 then .ofNat (code/2) else .negSucc (code/2)
def textCode (text : String) := text.toUTF8.data.foldl (fun code byte => code*256 + byte.toNat) 1
def textOf (value : Val) : Check String := do
  let code ← scalar value
  let bytes := (List.range (code.log2/8)).reverse.map fun index => (code >>> (8*index)).toUInt8
  need (String.fromUTF8? ⟨bytes.toArray⟩) "文本编码无效"

def unitVal := basic 0
def someVal := variant "some"
def noneVal := variant "none" unitVal

def itemsOf (value : Val) : Check (List Val) := do
  let some (.sequence count) := header value [] | throw "需要序列"
  return (List.range count).map fun index => view [.idx index] value

def tagOf (value : Val) : Check String := do
  let some (.variant tag) := header value [] | throw "需要变体"
  return tag

-- 表项的顺序不依赖 graft 之后平铺单元的物理次序。
def row (order : Nat) (key value : Val) := product [("order",basic order),("key",key),("value",value)]
def mapRows (value : Val) := value.filterMap fun item => match item.1 with
  | [.key key] => some (key,view [.key key] value) | _ => none

-- 每个自然数前有自定界的位宽；不把显示字符串或哈希当键身份。
private def packWords (words : List Nat) := words.foldl (fun acc word =>
  let width := word.log2+1
  (((acc <<< width) + word) <<< (width+1)) + (2^width-1)) 1

private def stepCode : Step → Nat
  | .field name => 4 * textCode name | .arm tag => 4 * textCode tag + 1
  | .idx index => 4 * index + 2 | .key key => 4 * key + 3

private def cellCode : Cell → Nat
  | .basic payload => 5 * payload | .product => 1 | .variant tag => 5 * textCode tag + 2
  | .family => 3 | .sequence length => 5 * length + 4

def keyCode (key : Val) : Nat :=
  let slots := key.map fun (path,cell) => (packWords (path.map stepCode),cellCode cell)
  packWords ((slots.mergeSort (fun left right => left.1 <= right.1)).flatMap fun (path,cell) => [path,cell])

def nextOrder (value : Val) : Check Nat := do
  let orders ← (mapRows value).mapM fun (_,item) => scalar (view [.field "order"] item)
  return orders.foldl (fun acc rank => max acc (rank+1)) 0

def scalarLiteral (ty : Ty) (raw : Json) : Check Val := do
  if let some width := floatWidth ty then return basic (width.bits (← readBinaryFloat width raw))
  if ty == .prim "fix" then return intVal (← readFixed raw)
  if ty == boolTy then return basic (if ← raw.getBool? then 1 else 0)
  if ty == unitTy then return unitVal
  if ty == .prim "text" then return basic (textCode (← raw.getStr?))
  if ty == .prim "entity" then return basic (← raw.getNat?)
  return intVal (← (← numericLiteral ty raw).getInt?)

def decodeVal (ds : List Decl) : Nat → Ty → Json → Check Val
  | 0, _, _ => throw "初值嵌套过深"
  | fuel+1, ty, raw => do
    let decode := decodeVal ds fuel
    match ty with
    | .named id =>
      let decl ← lookup ds id
      if decl.kind == .variant then
        let tag ← raw.getObjValAs? String "tag"
        let member ← need (decl.members.find? (·.name == tag)) "未知变体"
        let args ← raw.getObjValAs? (List Json) "args"
        match args with
        | [] => return variant tag unitVal
        | [arg] => return variant tag (← decode member.ty arg)
        | _ => throw "变体载荷数量不符"
      return product (← decl.members.mapM fun m => do return (m.name,← decode m.ty (← raw.getObjVal? m.name)))
    | .app (.prim "optional") element =>
      if raw == .null then return noneVal else return someVal (← decode element (← raw.getObjVal? "some"))
    | .app (.prim "array") element | .app (.prim "set") element =>
      return sequence (← (← raw.getArr?).toList.mapM (decode element))
    | .app (.app (.prim "fixedArray") element) size =>
      let items ← raw.getArr?
      if let some length := arrayLength size then
        require (length == items.size) "定长数组项数不符"
      return sequence (← items.toList.mapM (decode element))
    | .app (.app (.prim "map") keyTy) element | .app (.app (.prim "orderedMap") keyTy) element =>
      let entries ← fromJson? (α := List (Json × Json)) raw
      return family (← entries.zipIdx.mapM fun ((k,v),rank) => do
        let key ← decode keyTy k
        return (keyCode key,row rank key (← decode element v)))
    | _ => scalarLiteral ty raw

def decodeInput (ds : List Decl) : Nat → Ty → Json → Check Val
  | 0, _, _ => throw "输入嵌套过深"
  | fuel+1, ty, raw => do
    let decode := decodeInput ds fuel
    match ty with
    | .named id =>
      let decl ← lookup ds id
      if decl.kind == .variant then
        let (tag,args) ← if let .str tag := raw then pure (tag,[]) else do
          let [(tag,payload)] := (← raw.getObj?).toList | throw "输入变体格式不符"
          pure (tag,(← payload.getArr?).toList)
        let member ← need (decl.members.find? (·.name == tag)) "输入变体不存在"
        match args with
        | [] => require (member.ty == unitTy) "输入变体负载不符"; return variant tag unitVal
        | [arg] => return variant tag (← decode member.ty arg)
        | _ =>
          let types ← need (tupleFields member.ty) "输入变体负载不符"
          require (types.length == args.length) "输入变体负载项数不符"
          return variant tag (sequence (← (types.zip args).mapM fun (t,v) => decode t v))
      return product (← decl.members.mapM fun m => do return (m.name,← decode m.ty (← raw.getObjVal? m.name)))
    | .app (.prim "optional") element => if raw == .null then pure noneVal else someVal <$> decode element raw
    | .app (.prim "array") element => return sequence (← (← raw.getArr?).toList.mapM (decode element))
    | _ =>
      if let some (element,size) := fixedArray ty then
        let items ← raw.getArr?
        require (items.size == size) "定长数组项数不符"
        return sequence (← items.toList.mapM (decode element))
      if let some types := tupleFields ty then
        let items ← raw.getArr?
        require (items.size == types.length) "输入元组项数不符"
        return sequence (← (types.zip items.toList).mapM fun (t,v) => decode t v)
      scalarLiteral ty raw

def boolVal (flag : Bool) := basic flag.toNat

def inputVal : Nat → Json → Check Val
  | 0, _ => throw "输入嵌套过深"
  | fuel+1, raw => do
    match raw with
    | .null => return variant "null" unitVal
    | .bool flag => return variant "bool" (boolVal flag)
    | .num number => return variant "number" (product [("mantissa",intVal number.mantissa),("exponent",basic number.exponent)])
    | .str text => return variant "text" (basic (textCode text))
    | .arr xs => return variant "array" (sequence (← xs.toList.mapM (inputVal fuel)))
    | .obj fields => return variant "object" (product (← fields.toList.mapM fun (name,item) => do return (name,← inputVal fuel item)))

def fixedVal (raw : Int) : Check Val := intVal <$> fixedFormat.fit raw

def floatBinary (width : FloatWidth) (op : String) (left right : Val) : Except String Val := do
  let lhs := width.fromBits (← scalar left)
  let rhs := width.fromBits (← scalar right)
  let encode := fun number => basic (width.bits number)
  match op with
  | "eq" => return boolVal (lhs == rhs) | "ne" => return boolVal (!(lhs == rhs))
  | "lt" => return boolVal (decide (lhs < rhs)) | "le" => return boolVal (decide (lhs ≤ rhs))
  | "gt" => return boolVal (decide (rhs < lhs)) | "ge" => return boolVal (decide (rhs ≤ lhs))
  | "add" => return encode (lhs + rhs) | "sub" => return encode (lhs - rhs)
  | "mul" => return encode (lhs * rhs) | "div" => return encode (lhs / rhs)
  | "rem" => return encode (floatRemainder lhs rhs)
  | _ => throw "浮点数不支持这种运算"

def convertNumeric (src dst : Ty) (value : Val) : Except String Val := do
  if let some width := floatWidth src then
    let number := width.fromBits (← scalar value)
    if let some target := floatWidth dst then return basic (target.bits number)
    if dst == .prim "fix" then return ← fixedVal (floatInteger (number * 4294967296).round 64)
    let some fmt := intFormat dst | throw "目标不是整数类型"
    return intVal (← fmt.fit (floatInteger number 128))
  let fixed := src == .prim "fix"
  let raw ← intOf value
  if let some width := floatWidth dst then
    let sourceWidth := if fixed then FloatWidth.double else width
    let number := sourceWidth.fromBits (rationalBits sourceWidth (raw < 0) raw.natAbs (if fixed then 2^32 else 1))
    return basic (width.bits number)
  if dst == .prim "fix" then return ← fixedVal (if fixed then raw else raw * scale)
  let some fmt := intFormat dst | throw "目标不是整数类型"
  return intVal (← fmt.fit (if fixed then raw.tdiv scale else raw))

def binaryNumeric (op : String) (ty : Ty) (left right : Val) : Except String Val := do
  if let some width := floatWidth ty then return ← floatBinary width op left right
  let fixed := ty == .prim "fix"
  let read := intOf
  let lhs ← read left
  let rhs ← read right
  match op with
  | "eq" => return boolVal (lhs == rhs) | "ne" => return boolVal (lhs != rhs)
  | "lt" => return boolVal (decide (lhs < rhs)) | "le" => return boolVal (decide (lhs ≤ rhs))
  | "gt" => return boolVal (decide (lhs > rhs)) | "ge" => return boolVal (decide (lhs ≥ rhs))
  | _ => pure ()
  if rhs == 0 && (op == "div" || op == "rem") then throw "divide-zero"
  let raw ← match op with
    | "add" => pure (lhs + rhs) | "sub" => pure (lhs - rhs)
    | "mul" => pure (if fixed then lhs * rhs / scale else lhs * rhs)
    | "div" => pure ((if fixed then lhs * scale else lhs).tdiv rhs)
    | "rem" => pure (lhs.tmod rhs)
    | "shr" => pure (lhs / 2^(min 127 rhs.toNat))
    | "shl" => do
      let some fmt := intFormat ty | throw "移位需要整数"
      if rhs < 0 || rhs >= 128 || !(decide (-(2^127) ≤ lhs * 2^rhs.toNat ∧ lhs * 2^rhs.toNat < (2^127 : Int))) then
        match fmt.mode with
        | .checked => throw "overflow" | .sat => pure fmt.upper
        | .wrap => pure (lhs * 2^(rhs % 128).toNat)
      else pure (lhs * 2^rhs.toNat)
    | _ => throw "未知数值运算"
  if fixed then fixedVal raw else
    let some fmt := intFormat ty | throw "运算需要整数"
    return intVal (← fmt.fit raw)

end Faux.Core
