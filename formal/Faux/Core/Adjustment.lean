import Faux.Core.RuntimeValue
import Init.Data.Rat.Lemmas

namespace Faux.Core
open Lean

private def decimalRat (number : JsonNumber) : Rat := Rat.divInt number.mantissa (10^number.exponent)

private def bitsRat (width : FloatWidth) (bits : Nat) : Option Rat := do
  let (fraction,bias) : Nat × Nat := if width == .single then (23,127) else (52,1023)
  let unit := 2^fraction
  let exponent := bits / unit % (2*bias+2)
  guard (exponent != 2*bias+1)
  let significand : Int := bits % unit + (if exponent == 0 then 0 else unit)
  let signed := if bits / unit > 2*bias+1 then -significand else significand
  let shift : Int := (max 1 exponent : Nat) - (bias : Int) - fraction
  return Rat.divInt (signed * 2^shift.toNat) (2^(-shift).toNat)

private def literalRat (ty : Ty) (raw : Json) : Option Rat := do
  if let .num number := raw then
    if let some width := floatWidth ty then
      guard (width.fromBits (rationalBits width (number.mantissa < 0) number.mantissa.natAbs (10^number.exponent))).isFinite
    return decimalRat number
  let width ← floatWidth ty
  bitsRat width (← (raw.getObjValAs? Nat "bits").toOption)

inductive AdjustmentKind where | add | scale | atLeast | atMost
  deriving BEq

structure Adjustment where
  kind : AdjustmentKind
  amount : Option Rat

def modifier (patch : Patch) : Option Adjustment := do
  let (kind,raw) ← match patch.advice with
    | .add raw => some (.add,raw) | .scale raw => some (.scale,raw)
    | .atLeast raw => some (.atLeast,raw) | .atMost raw => some (.atMost,raw) | _ => none
  return ⟨kind,literalRat patch.api.result raw⟩

private def amounts (mods : List Adjustment) (kind : AdjustmentKind) :=
  mods.filterMap fun item => if item.kind == kind then item.amount else none

def exactAdjustment (mods : List Adjustment) (value : Rat) : Rat :=
  let scaled := (value + (amounts mods .add).foldr (· + ·) 0) * (amounts mods .scale).foldr (· * ·) 1
  (amounts mods .atMost).foldr min ((amounts mods .atLeast).foldr max scaled)

private theorem exactAdjustment_perm (perm : left.Perm right) (value : Rat) :
    exactAdjustment left value = exactAdjustment right value := by
  have reorder (kind : AdjustmentKind) : (amounts left kind).Perm (amounts right kind) := perm.filterMap _
  dsimp only [exactAdjustment]
  rw [(reorder .add).foldr_eq' (by intros; apply Rat.add_left_comm),
      (reorder .scale).foldr_eq' (by intros; grind [Rat.mul_assoc, Rat.mul_comm]),
      (reorder .atLeast).foldr_eq' (f := max) (by intros; grind), (reorder .atMost).foldr_eq' (f := min) (by intros; grind)]

def adjustValue (mods : List Adjustment) (ty : Ty) (value : Val) : Check Val := do
  if mods.isEmpty then return value
  if mods.any (·.amount.isNone) then throw "overflow"
  if let some width := floatWidth ty then
    let initial ← need (bitsRat width (← scalar value)) "overflow"
    let result := exactAdjustment mods initial
    let bits := rationalBits width (result.num < 0) result.num.natAbs result.den
    let _ ← need (bitsRat width bits) "overflow"
    return basic bits
  let initial ← intOf value
  if ty == .prim "fix" then
    let result := exactAdjustment mods (Rat.divInt initial scale)
    return intVal (← fixedFormat.fit (result * (scale : Rat)).floor)
  let format ← need (intFormat ty) "调整需要数值类型"
  return intVal (← format.fit (exactAdjustment mods (Rat.ofInt initial)).floor)

theorem adjustValue_perm (perm : left.Perm right) (ty : Ty) (value : Val) :
    adjustValue left ty value = adjustValue right ty value := by
  have empty : left.isEmpty = right.isEmpty := by
    cases left <;> cases right <;> simp_all [List.perm_nil, List.nil_perm]
  have invalid := perm.any_eq (f := fun item => item.amount.isNone)
  simp only [adjustValue, empty, invalid, exactAdjustment_perm perm]

end Faux.Core
