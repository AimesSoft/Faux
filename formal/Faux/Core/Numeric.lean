import Faux.Core.BinaryFloat

namespace Faux.Core
open Lean

inductive OverflowMode where | checked | wrap | sat
  deriving BEq

structure IntFormat where
  bits : Nat
  signed : Bool
  mode : OverflowMode

private def plainFormat (name : String) : Option IntFormat := do
  let (bits,signed) ← [(8,true),(16,true),(32,true),(64,true),(8,false),(16,false),(32,false),(64,false)].find? fun (bits,signed) =>
    name == (if signed then "i" else "u") ++ toString bits
  return ⟨bits,signed,.checked⟩

def intFormat : Ty → Option IntFormat
  | .prim name => plainFormat name
  | .app (.prim "Wrap") (.prim name) => (plainFormat name).map fun fmt => {fmt with mode := .wrap}
  | .app (.prim "Sat") (.prim name) => (plainFormat name).map fun fmt => {fmt with mode := .sat}
  | _ => none

def IntFormat.lower (fmt : IntFormat) : Int := if fmt.signed then -(2^(fmt.bits-1)) else 0
def IntFormat.upper (fmt : IntFormat) : Int := fmt.lower + 2^fmt.bits - 1
def IntFormat.contains (fmt : IntFormat) (value : Int) := fmt.lower <= value && value <= fmt.upper

def IntFormat.fit (fmt : IntFormat) (value : Int) : Except String Int :=
  match fmt.mode with
  | .checked => if fmt.contains value then .ok value else .error "overflow"
  | .wrap => .ok ((value - fmt.lower) % 2^fmt.bits + fmt.lower)
  | .sat => .ok (max fmt.lower (min fmt.upper value))

private def fixedFormat : IntFormat := ⟨64,true,.checked⟩
private def scale : Int := 2^32

private def readFixed (value : Json) : Except String Int := do
  let number ← value.getNum?
  let scaled := number.mantissa * scale
  let divisor : Int := 10^number.exponent
  unless fixedFormat.lower * divisor <= scaled && scaled <= fixedFormat.upper * divisor do throw "定点字面量越界"
  return scaled.sign * ((scaled.natAbs + divisor / 2) / divisor)

private def writeFixed (raw : Int) : Except String Json := do
  let raw ← fixedFormat.fit raw
  if raw == 0 then return toJson (0 : Int)
  return .num ⟨raw * 5^32,32⟩

def isNumeric (ty : Ty) := (intFormat ty).isSome || ty == .prim "fix" || (floatWidth ty).isSome

def numericLiteral (ty : Ty) (value : Json) : Except String Json := do
  if let some width := floatWidth ty then return writeBinaryFloat width (← readBinaryFloat width value)
  if ty == .prim "fix" then return ← writeFixed (← readFixed value)
  let some fmt := intFormat ty | throw "不是整数类型"
  let number ← value.getNum?
  let divisor : Int := 10^number.exponent
  let whole := number.mantissa / divisor
  unless whole * divisor == number.mantissa && fmt.contains whole do throw "整数字面量越界或不是整数"
  return toJson whole

def convertNumeric (src dst : Ty) (value : Json) : Except String Json := do
  if let some width := floatWidth src then
    let number ← readBinaryFloat width value
    if let some target := floatWidth dst then return writeBinaryFloat target number
    if dst == .prim "fix" then return ← writeFixed (floatInteger (number * 4294967296).round 64)
    let some fmt := intFormat dst | throw "目标不是整数类型"
    return toJson (← fmt.fit (floatInteger number 128))
  let fixed := src == .prim "fix"
  let raw ← if fixed then readFixed value else value.getInt?
  if let some width := floatWidth dst then
    let sourceWidth := if fixed then FloatWidth.double else width
    let number := sourceWidth.fromBits (rationalBits sourceWidth (raw < 0) raw.natAbs (if fixed then 2^32 else 1))
    return writeBinaryFloat width number
  if dst == .prim "fix" then return ← writeFixed (if fixed then raw else raw * scale)
  let some fmt := intFormat dst | throw "目标不是整数类型"
  return toJson (← fmt.fit (if fixed then raw.tdiv scale else raw))

def comparison (op : String) := ["eq","ne","lt","le","gt","ge"].contains op

def numericSignature (op : String) (left right result : Ty) :=
  if left == .prim "entity" then left == right && result == .prim "bool" && ["eq","ne"].contains op
  else if op == "shl" || op == "shr" then (intFormat left).isSome && (intFormat right).isSome && left == result
  else isNumeric left && left == right && (if comparison op then result == .prim "bool"
    else ["add","sub","mul","div","rem"].contains op && result == left)

def binaryNumeric (op : String) (ty : Ty) (left right : Json) : Except String Json := do
  if let some width := floatWidth ty then return ← floatBinary width op left right
  let fixed := ty == .prim "fix"
  let read := if fixed then readFixed else Json.getInt?
  let lhs ← read left
  let rhs ← read right
  match op with
  | "eq" => return toJson (lhs == rhs) | "ne" => return toJson (lhs != rhs)
  | "lt" => return toJson (decide (lhs < rhs)) | "le" => return toJson (decide (lhs ≤ rhs))
  | "gt" => return toJson (decide (lhs > rhs)) | "ge" => return toJson (decide (lhs ≥ rhs))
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
  if fixed then writeFixed raw else
    let some fmt := intFormat ty | throw "运算需要整数"
    return toJson (← fmt.fit raw)

end Faux.Core
