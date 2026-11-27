import Faux.Machine
import Faux.Schema

namespace Faux.B

inductive Effect | read | write | emit | inspectQueue | suspend | op (name : Nat)
  deriving DecidableEq
abbrev Row := List Effect
inductive Param | value (ty : Ty) | place (ty : Ty) | consume (name : Nat)
def Param.mode : Param → Mode
  | .value _ => .value | .place _ => .inoutArg | .consume _ => .consume
structure Signature where
  params : List Param
  result : Ty
  effects : Row
inductive SortB | data (ty : Ty) | place (ty : Ty) | name (id : Nat) | fn (sig : Signature)
  | projector (part : Step) (base child : Ty)

structure Interface where
  root : Ty
  functions : List Signature
  operations : Nat → Option (Ty × Ty)
  handlers : List Nat

inductive HasSig (api : Interface) : Prim → Signature → Prop where
  | user : api.functions[index]? = some sig → HasSig api (.user index) sig
  | plus : HasSig api .add ⟨[.value .basic,.value .basic], .basic, []⟩
  | divide : HasSig api .divide ⟨[.value .basic,.value .basic], .basic, []⟩
  | read : HasSig api .read ⟨[.place ty], ty, [.read]⟩
  | tryRead : HasSig api .tryRead ⟨[.place ty], .sum [("none",.basic),("some",ty)], [.read]⟩
  | write : HasSig api .write ⟨[.place ty,.value ty], .basic, [.write]⟩
  | edit : LegalAction ty action → HasSig api (.edit action) ⟨[.place ty], .basic, [.write]⟩
  | emit : HasSig api .emit ⟨[.value .basic], .basic, [.emit]⟩
  | count : HasSig api .publicCount ⟨[], .basic, [.inspectQueue]⟩
  | op : api.operations name = some (input,output) → HasSig api (.op name) ⟨[.value input], output, [.op name]⟩

inductive Pass (row : Row) : Param → SortB → Delta → Delta → Prop where
  | value : Pass row (.value ty) (.data ty) delta delta
  | snapshot : Effect.read ∈ row → Pass row (.value ty) (.place ty) delta delta
  | forward : Pass row (.place ty) (.place ty) delta delta
  | move : MoveArg before name after_ → Pass row (.consume name) (.name name) before after_

def bareBase : Term → Option Nat
  | .root => some 0 | .var i => some (i+1) | _ => none

def placeBase : Term → Option Nat
  | .call (.fn (.project _)) [parent] => placeBase parent
  | term => bareBase term

def knownOverlap (a b : Term) : Bool :=
  (bareBase a).any (fun key => placeBase b == some key) ||
  (bareBase b).any (fun key => placeBase a == some key)

def components : Term → Path
  | .call (.fn (.project part)) [parent] => components parent ++ [part]
  | _ => []

def adjacentClash (a b : Term) := (placeBase a).any fun key => placeBase b == some key &&
  (decide (components a <+: components b) || decide (components b <+: components a))

def bareClash (arg : Term) : Param → List Term → List Param → Bool
  | .place _, args, params => (args.zip params).any fun
      | (other, .place _) => knownOverlap arg other | _ => false
  | _, _, _ => false

def headClash (arg : Term) (p : Param) (args : List Term) (params : List Param) :=
  bareClash arg p args params || match p,args,params with
    | .place _, b :: _, .place _ :: _ => adjacentClash arg b | _,_,_ => false

mutual
inductive Checks (api : Interface) : List SortB → Row → Term → SortB → Delta → Delta → Prop where
  | lit : HasType val ty → Checks api env row (.lit val) (.data ty) delta delta
  | name (key : Nat) : Checks api env row (.lit (basic key)) (.name key) delta delta
  | var {env : List SortB} : env[i]? = some sort → Checks api env row (.var i) sort delta delta
  | fn : HasSig api f sig → Checks api env row (.fn f) (.fn sig) delta delta
  | root : Checks api env row .root (.place api.root) delta delta
  | project : Component base part child → Effect.read ∈ row → Checks api env row term (.place base) pre post →
      Checks api env row (.call (.fn (.project part)) [term]) (.place child) pre post
  | bind : Checks api env row rhs sort pre mid → Checks api (sort :: env) row body result mid post →
      Checks api env row (.bind rhs body) result pre post
  | cond : Checks api env row test (.data .basic) pre mid → Checks api env row yes result mid post →
      Checks api env row no result mid post → Checks api env row (.cond test yes no) result pre post
  | call : Checks api env row target (.fn sig) pre mid → ChecksArgs api env row args sig.params mid post →
      (∀ eff ∈ sig.effects, eff ∈ row) → Checks api env row (.call target args) (.data sig.result) pre post
  | yieldTask : Effect.suspend ∈ row → Checks api env row .yieldTask (.data .basic) delta delta
  | handle : name ∈ api.handlers → api.operations name = some (input,output) →
      Checks api env (.op name :: row) body result pre post →
      (∀ delta, Checks api (.data input :: env) row clause (.data output) delta delta) →
      Checks api env row (.handle name body clause) result pre post
inductive ChecksArgs (api : Interface) : List SortB → Row → List Term → List Param → Delta → Delta → Prop where
  | nil : ChecksArgs api env row [] [] delta delta
  | cons : Checks api env row arg sort pre mid → Pass row param sort mid rest →
      ChecksArgs api env row args params rest post → headClash arg param args params = false →
      ChecksArgs api env row (arg :: args) (param :: params) pre post
end

def staticClash : List Term → List Param → Bool
  | arg :: args, param :: params => headClash arg param args params || staticClash args params
  | _, _ => false

theorem checked_no_static_clash (checked : ChecksArgs api env row args params pre post) :
    staticClash args params = false := by
  induction args generalizing params pre with
  | nil => rfl
  | cons arg args ih => cases checked with | cons _ _ tail ok => simp [staticClash, ok, ih tail]

theorem repeated_consume_rejected (unique : before.Nodup)
    (first : Pass row (.consume name) sort before mid) : ¬ Pass row (.consume name) other mid post := by
  cases first with | move transfer₁ =>
    intro second; cases second with | move transfer₂ =>
      have conflict := transfer_sound.mpr transfer₂
      rw [no_second_transfer unique transfer₁] at conflict
      contradiction

end Faux.B
