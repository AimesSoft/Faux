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

def fixedFormat : IntFormat := ⟨64,true,.checked⟩
def scale : Int := 2^32

def readFixed (value : Json) : Except String Int := do
  let number ← value.getNum?
  let scaled := number.mantissa * scale
  let divisor : Int := 10^number.exponent
  unless fixedFormat.lower * divisor <= scaled && scaled <= fixedFormat.upper * divisor do throw "定点字面量越界"
  return scaled.sign * ((scaled.natAbs + divisor / 2) / divisor)

def writeFixed (raw : Int) : Except String Json := do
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

def comparison (op : String) := ["eq","ne","lt","le","gt","ge"].contains op

def adjustmentLiteral (ty : Ty) (raw : Json) :=
  ((intFormat ty).any (·.mode == .checked) || ty == .prim "fix" || (floatWidth ty).isSome) &&
  (numericLiteral ty raw).isOk

def numericSignature (op : String) (left right result : Ty) :=
  if left == .prim "entity" then left == right && result == .prim "bool" && ["eq","ne"].contains op
  else if op == "shl" || op == "shr" then (intFormat left).isSome && (intFormat right).isSome && left == result
  else isNumeric left && left == right && (if comparison op then result == .prim "bool"
    else ["add","sub","mul","div","rem"].contains op && result == left)

end Faux.Core
