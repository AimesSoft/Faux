import Faux.Core.Numeric

namespace Faux.FixWords

abbrev Word := BitVec 32
structure Pair where
  high : Word
  low : Word
  deriving DecidableEq

inductive Digits where
  | sign (negative : Bool)
  | bit (digit : Bool) (rest : Digits)
  deriving DecidableEq

def digit (flag : Bool) : Int := if flag then 1 else 0

def value : Digits → Int
  | .sign flag => -digit flag
  | .bit flag rest => digit flag + 2 * value rest

def complement : Digits → Digits
  | .sign flag => .sign (!flag)
  | .bit flag rest => .bit (!flag) (complement rest)

theorem complement_value (bits : Digits) : value (complement bits) = -value bits-1 := by
  induction bits with
  | sign flag => cases flag <;> rfl
  | bit flag rest ih => cases flag <;> simp [value,complement,digit,ih] <;> omega

def increment : Digits → Digits
  | .sign true => .sign false
  | .sign false => .bit true (.sign false)
  | .bit false rest => .bit true rest
  | .bit true rest => .bit false (increment rest)

theorem increment_value (bits : Digits) : value (increment bits) = value bits+1 := by
  induction bits with
  | sign flag => cases flag <;> rfl
  | bit flag rest ih => cases flag <;> simp [increment,value,digit,ih] <;> omega

def negate (bits : Digits) := increment (complement bits)
def decrement (bits : Digits) := complement (increment (complement bits))

def addCarry : Digits → Digits → Bool → Digits
  | .sign false, rhs, carry | rhs, .sign false, carry => if carry then increment rhs else rhs
  | .sign true, rhs, carry | rhs, .sign true, carry => if carry then rhs else decrement rhs
  | .bit left more, .bit right other, carry =>
    .bit (left ^^ right ^^ carry) (addCarry more other ((left && right) || ((left ^^ right) && carry)))

theorem addCarry_value (lhs rhs : Digits) (carry : Bool) :
    value (addCarry lhs rhs carry) = value lhs + value rhs + digit carry := by
  induction lhs generalizing rhs carry with
  | sign left => cases left <;> cases rhs <;> rename_i right <;> cases right <;> cases carry <;>
      simp [addCarry,value,digit,decrement,increment_value,complement_value] <;> omega
  | bit left more ih => cases rhs with
    | sign right => cases right <;> cases carry <;> simp [addCarry,value,digit,decrement,increment_value,complement_value] <;> omega
    | bit right other => cases left <;> cases right <;> cases carry <;> simp [addCarry,value,digit,ih] <;> omega

def product (lhs : Digits) : Digits → Digits
  | .sign negative => if negative then negate lhs else .sign false
  | .bit low rest =>
    let high := Digits.bit false (product lhs rest)
    if low then addCarry lhs high false else high

theorem product_value (lhs rhs : Digits) : value (product lhs rhs) = value lhs * value rhs := by
  induction rhs with
  | sign flag => cases flag <;> simp [product,negate,value,digit,increment_value,complement_value]
  | bit flag rest ih => cases flag <;> simp [product,value,digit,addCarry_value,ih,Int.mul_add] <;> grind

def insertWord : Nat → Word → Digits → Digits
  | 0, _, tail => tail
  | count+1, word, tail => .bit (word.toNat % 2 == 1) (insertWord count (word >>> 1) tail)

private theorem insert_value (count : Nat) (word : Word) (tail : Digits) (bound : word.toNat < 2^count) :
    value (insertWord count word tail) = (word.toNat : Int) + 2^count * value tail := by
  induction count generalizing word with
  | zero => simp_all [insertWord]
  | succ count ih =>
    have smaller : (word >>> 1).toNat < 2^count := by
      simp [BitVec.toNat_ushiftRight,Nat.shiftRight_eq_div_pow,Nat.pow_succ] at *; omega
    have twice (z : Int) : (2:Int)^count * 2 * z = 2 * (2^count * z) := by grind
    simp [insertWord,value,ih _ smaller,BitVec.toNat_ushiftRight,Nat.shiftRight_eq_div_pow,Int.pow_succ,
      Int.mul_add,twice,digit] <;> split <;> omega

def unpack (words : Pair) := insertWord 32 words.low (insertWord 32 words.high (.sign words.high.msb))
def raw (words : Pair) : Int := 4294967296 * words.high.toInt + words.low.toNat

theorem raw_bits (words : Pair) : raw words = (words.high ++ words.low).toInt := by rw [BitVec.toInt_append]; rfl

theorem unpack_value (words : Pair) : value (unpack words) = raw words := by
  have high := words.high.isLt
  have low := words.low.isLt
  simp [unpack, insert_value _ _ _ high, insert_value _ _ _ low, value, raw, BitVec.toInt_eq_toNat_cond, digit,
    BitVec.msb_eq_decide]; repeat' split <;> try omega

def uncons : Digits → Bool × Digits
  | .bit flag tail => (flag,tail) | .sign flag => (flag,.sign flag)

theorem uncons_value (bits : Digits) : value bits = digit (uncons bits).1 + 2 * value (uncons bits).2 := by
  cases bits with
  | bit => rfl
  | sign flag => cases flag <;> rfl

def takeWord : Nat → Digits → Word × Digits
  | 0, bits => (0,bits)
  | count+1, bits =>
    let (flag,more) := uncons bits
    let (word,rest) := takeWord count more
    (word + word + (if flag then 1 else 0),rest)

private theorem take_value (count : Nat) (bits : Digits) (bound : count ≤ 32) :
    (takeWord count bits).1.toNat < 2^count ∧
    value bits = ((takeWord count bits).1.toNat : Int) + 2^count * value (takeWord count bits).2 := by
  induction count generalizing bits with
  | zero => simp [takeWord]
  | succ count ih =>
    obtain ⟨small,eqn⟩ := ih (uncons bits).2 (by omega)
    have limit : 2^(count+1) ≤ 2^32 := Nat.pow_le_pow_right (by decide) bound
    have eqBits := uncons_value bits
    rw [eqn] at eqBits
    have twice (z : Int) : (2:Int)^count * 2 * z = 2 * (2^count * z) := by grind
    cases flag : (uncons bits).1 <;>
      simp [takeWord,flag,BitVec.toNat_add,Nat.pow_succ,Int.pow_succ, digit,Int.mul_add,twice] at * <;> omega

def signOnly (negative : Bool) : Digits → Bool
  | .sign flag => flag == negative
  | .bit flag rest => flag == negative && signOnly negative rest

theorem signOnly_iff (negative : Bool) (bits : Digits) :
    signOnly negative bits = true ↔ value bits = -digit negative := by
  induction bits with
  | sign flag => cases flag <;> cases negative <;> decide
  | bit flag rest ih => cases flag <;> cases negative <;> simp_all [signOnly,value,digit] <;> omega

def pack (bits : Digits) : Option Pair := do
  let (low,more) := takeWord 32 bits
  let (high,tail) := takeWord 32 more
  guard (signOnly high.msb tail)
  return ⟨high,low⟩

def checked64 (number : Int) : Option Int :=
  if -(2^63) ≤ number && number < 2^63 then some number else none

theorem checked64_core (number : Int) : checked64 number = (Core.fixedFormat.fit number).toOption := by
  simp [checked64, Core.IntFormat.fit, Core.fixedFormat, Core.IntFormat.contains, Core.IntFormat.upper, Core.IntFormat.lower]
  split <;> split <;> simp_all [Except.toOption] <;> omega

theorem pack_checked (bits : Digits) : (pack bits).map raw = checked64 (value bits) := by
  obtain ⟨_,lowEq⟩ := take_value 32 bits (by decide)
  obtain ⟨_,highEq⟩ := take_value 32 (takeWord 32 bits).2 (by decide)
  rw [highEq] at lowEq
  cases lowFound : takeWord 32 bits with | mk low more => ?_
  rw [lowFound] at lowEq
  cases highFound : takeWord 32 more with | mk high tail => ?_
  change value bits = ↑low.toNat + 2^32 * (↑(takeWord 32 more).1.toNat + 2^32 * value (takeWord 32 more).2) at lowEq
  rw [highFound] at lowEq
  have highLt := high.isLt
  have lowLt := low.isLt
  by_cases sign : signOnly high.msb tail = true
  all_goals simp [pack,lowFound,highFound,sign,guard,checked64,raw,BitVec.toInt_eq_toNat_cond]
  all_goals simp [signOnly_iff, digit, BitVec.msb_eq_decide] at sign
  all_goals simp at lowEq highLt lowLt
  all_goals try simp only [failure, Alternative.failure, Option.bind_none]
  all_goals grind

def shiftRight : Nat → Digits → Digits
  | 0, bits => bits | count+1, bits => (uncons (shiftRight count bits)).2

def shiftLeft : Nat → Digits → Digits
  | 0, bits => bits | count+1, bits => .bit false (shiftLeft count bits)

theorem right_value (count : Nat) (bits : Digits) : value (shiftRight count bits) = value bits / 2^count := by
  induction count with
  | zero => simp [shiftRight]
  | succ count ih =>
    have eqn := uncons_value (shiftRight count bits)
    rw [ih] at eqn
    simp only [shiftRight,Int.pow_succ, ← Int.ediv_ediv_of_nonneg (Int.pow_nonneg (by decide : 0 ≤ (2:Int)))]
    cases flag : (uncons (shiftRight count bits)).1 <;> simp [digit,flag] at eqn <;> omega

theorem left_value (count : Nat) (bits : Digits) : value (shiftLeft count bits) = value bits * 2^count := by
  induction count with
  | zero => simp [shiftLeft]
  | succ count ih => simp [shiftLeft,value,digit,ih,Int.pow_succ]; grind

def add (lhs rhs : Pair) := pack (addCarry (unpack lhs) (unpack rhs) false)
def sub (lhs rhs : Pair) := pack (addCarry (unpack lhs) (complement (unpack rhs)) true)
def mul (lhs rhs : Pair) := pack (shiftRight 32 (product (unpack lhs) (unpack rhs)))
def shl (words : Pair) (count : Nat) := pack (shiftLeft count (unpack words))
def shr (words : Pair) (count : Nat) := pack (shiftRight count (unpack words))
def lt (lhs rhs : Pair) := lhs.high.slt rhs.high || (lhs.high == rhs.high && lhs.low < rhs.low)

theorem add_eq (lhs rhs : Pair) : (add lhs rhs).map raw = checked64 (raw lhs + raw rhs) := by
  simp [add,pack_checked,addCarry_value,unpack_value,digit]
theorem sub_eq (lhs rhs : Pair) : (sub lhs rhs).map raw = checked64 (raw lhs - raw rhs) := by
  simp [sub,pack_checked,addCarry_value,complement_value,unpack_value,digit]; congr 1; omega
theorem mul_eq (lhs rhs : Pair) : (mul lhs rhs).map raw = checked64 ((raw lhs * raw rhs) / 2^32) := by
  simp [mul,pack_checked,right_value,product_value,unpack_value]
theorem shl_eq (words : Pair) (count : Nat) : (shl words count).map raw = checked64 (raw words * 2^count) := by
  simp [shl,pack_checked,left_value,unpack_value]
theorem shr_eq (words : Pair) (count : Nat) : (shr words count).map raw = checked64 (raw words / 2^count) := by
  simp [shr,pack_checked,right_value,unpack_value]
theorem lt_eq (lhs rhs : Pair) : lt lhs rhs = decide (raw lhs < raw rhs) := by
  have := lhs.low.isLt
  have := rhs.low.isLt
  apply Bool.eq_iff_iff.mpr
  change ((lhs.high.slt rhs.high || (lhs.high == rhs.high && lhs.low < rhs.low)) = true) ↔ _
  simp only [Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq,
    BitVec.slt_iff_toInt_lt, BitVec.lt_def, ← BitVec.toInt_inj]; unfold raw; omega

end Faux.FixWords
