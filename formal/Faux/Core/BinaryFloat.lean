import Faux.Core.Artifact

namespace Faux.Core
open Lean

inductive FloatWidth where | single | double
  deriving BEq

def floatWidth : Ty → Option FloatWidth
  | .prim "f32" => some .single | .prim "f64" => some .double | _ => none

private def FloatWidth.fraction : FloatWidth → Nat | .single => 23 | .double => 52
private def FloatWidth.bias : FloatWidth → Nat | .single => 127 | .double => 1023

private def roundEven (num den : Nat) :=
  let whole := num / den
  let rest := num % den * 2
  if rest > den || (rest == den && whole % 2 == 1) then whole + 1 else whole

def rationalBits (width : FloatWidth) (negative : Bool) (num den : Nat) : Nat := Id.run do
  let unit := 2^width.fraction
  let infinity := (2*width.bias+1)*unit
  let sign := if negative then infinity + unit else 0
  if num == 0 then return sign
  let guess := (num.log2 : Int) - den.log2
  let below := num * 2^(-guess).toNat < den * 2^guess.toNat
  let exponent := max (1 - (width.bias : Int)) (guess - (if below then 1 else 0))
  if exponent > width.bias then return sign + infinity
  let shift := (width.fraction : Int) - exponent
  let mantissa := roundEven (num * 2^shift.toNat) (den * 2^(-shift).toNat)
  return sign + min infinity ((exponent + width.bias - 1).toNat * unit + mantissa)

def FloatWidth.fromBits (width : FloatWidth) (bits : Nat) : Float := match width with
  | .single => (Float32.ofBits bits.toUInt32).toFloat | .double => Float.ofBits bits.toUInt64

def FloatWidth.bits (width : FloatWidth) (value : Float) : Nat := match width with
  | .single => value.toFloat32.toBits.toNat | .double => value.toBits.toNat

def readBinaryFloat (width : FloatWidth) (value : Json) : Except String Float := do
  if let .num number := value then
    return width.fromBits (rationalBits width (number.mantissa < 0) number.mantissa.natAbs (10^number.exponent))
  let bits ← value.getObjValAs? Nat "bits"
  unless bits < (if width == .single then 2^32 else 2^64) do throw "浮点位型越界"
  return width.fromBits bits

private def dyadic (value : Float) : Int × Int :=
  let bits := value.toBits.toNat
  let exponent : Nat := bits / 2^52 % 2048
  let mantissa : Int := Int.ofNat (bits % 2^52 + (if exponent == 0 then 0 else 2^52))
  (if bits >= 2^63 then -mantissa else mantissa, (max 1 exponent : Int) - 1075)

def floatInteger (value : Float) (bits : Nat) : Int := Id.run do
  let bound : Int := 2^(bits-1)
  if value.isNaN then return 0
  if value.isInf then return if value < 0 then -bound else bound-1
  let (mantissa,shift) := dyadic value
  return max (-bound) (min (bound-1) ((mantissa * 2^shift.toNat).tdiv (2^(-shift).toNat)))

def writeBinaryFloat (width : FloatWidth) (value : Float) : Json := Id.run do
  let bits := width.bits value
  let rounded := width.fromBits bits
  if !rounded.isFinite || (rounded == 0 && bits != 0) then return Json.mkObj [("bits",toJson bits)]
  if rounded == 0 then return toJson (0 : Nat)
  let (mantissa,shift) := dyadic rounded
  if shift >= 0 then return toJson (mantissa * 2^shift.toNat)
  return .num ⟨mantissa * 5^(-shift).toNat,(-shift).toNat⟩

private def floatRemainder (left right : Float) : Float := Id.run do
  if left.isNaN || right.isNaN || left.isInf || right == 0 then return 0 / 0
  if right.isInf || left == 0 then return left
  let (lhs,leftShift) := dyadic left
  let (rhs,rightShift) := dyadic right
  let shift := min leftShift rightShift
  let rest := (lhs.natAbs * 2^(leftShift-shift).toNat) % (rhs.natAbs * 2^(rightShift-shift).toNat)
  return FloatWidth.double.fromBits (rationalBits .double (lhs < 0) (rest * 2^shift.toNat) (2^(-shift).toNat))

def floatBinary (width : FloatWidth) (op : String) (left right : Json) : Except String Json := do
  let lhs ← readBinaryFloat width left
  let rhs ← readBinaryFloat width right
  match op with
  | "eq" => return toJson (lhs == rhs) | "ne" => return toJson (!(lhs == rhs))
  | "lt" => return toJson (decide (lhs < rhs)) | "le" => return toJson (decide (lhs ≤ rhs))
  | "gt" => return toJson (decide (rhs < lhs)) | "ge" => return toJson (decide (rhs ≤ lhs))
  | "add" => return writeBinaryFloat width (lhs + rhs) | "sub" => return writeBinaryFloat width (lhs - rhs)
  | "mul" => return writeBinaryFloat width (lhs * rhs) | "div" => return writeBinaryFloat width (lhs / rhs)
  | "rem" => return writeBinaryFloat width (floatRemainder lhs rhs)
  | _ => throw "浮点数不支持这种运算"

end Faux.Core
