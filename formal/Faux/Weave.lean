import Faux.ConfigTyping

namespace Faux.B.W

def underBinder (ren : Nat → Nat) : Nat → Nat
  | 0 => 0 | i+1 => ren i + 1

mutual
def rename (ren : Nat → Nat) : Term → Term
  | .var i => .var (ren i)
  | .bind rhs body => .bind (rename ren rhs) (rename (underBinder ren) body)
  | .handle op body clause => .handle op (rename ren body) (rename (underBinder ren) clause)
  | .cond t y n => .cond (rename ren t) (rename ren y) (rename ren n)
  | .call f args => .call (rename ren f) (renameArgs ren args)
  | t => t
def renameArgs (ren : Nat → Nat) : List Term → List Term
  | [] => [] | t :: ts => rename ren t :: renameArgs ren ts
end

inductive Body
  | next | yieldTask | num (value : Nat) | localVar (index : Nat)
  | load (slot : Nat) | store (slot : Nat) (value : Body)
  | plus (left right : Body) | emit (value : Body)
  | bind (rhs body : Body) | cond (test yes no : Body)
  deriving Repr

def app (fn : Prim) (args : List Term) := Term.call (.fn fn) args

def Body.lower (host : Nat → Nat) (down : Nat → Term) (depth : Nat) : Body → Term
  | .next => down depth | .yieldTask => .yieldTask | .num n => .lit (basic n) | .localVar i => .var i
  | .load i => app .read [.var (depth + host i)]
  | .store i val => app .write [.var (depth + host i), val.lower host down depth]
  | .plus a b => app .add [a.lower host down depth, b.lower host down depth]
  | .emit a => app .emit [a.lower host down depth]
  | .bind a b => .bind (a.lower host down depth) (b.lower host down (depth+1))
  | .cond a b c => .cond (a.lower host down depth) (b.lower host down depth) (c.lower host down depth)

def before (event : Nat) : Body := .bind (.emit (.num event)) .next
def after (event : Nat) : Body := .bind .next (.bind (.emit (.num event)) (.localVar 1))
def modify (inc : Nat) : Body := .plus .next (.num inc)
def replace (n : Nat) : Body := .num n

def Body.calls : Body → Nat
  | .next => 1 | .yieldTask | .num _ | .localVar _ | .load _ => 0
  | .store _ v | .emit v => v.calls
  | .bind a b | .plus a b => a.calls + b.calls
  | .cond t y n => t.calls + y.calls + n.calls
abbrev NoNext := { b : Body // b.calls = 0 }
def beforeDo (act : NoNext) : Body := .bind act.val .next
def afterDo (act : NoNext) : Body := .bind .next (.bind act.val (.localVar 1))
def modifyWith (act : NoNext) : Body := .bind .next act.val
def replaceWith (act : NoNext) : Body := act.val
theorem sugar_calls (action : NoNext) : (beforeDo action).calls = 1 ∧ (afterDo action).calls = 1 ∧
    (modifyWith action).calls = 1 ∧ (replaceWith action).calls = 0 := by
  simp [beforeDo,afterDo,modifyWith,replaceWith,Body.calls,action.property]
theorem replace_independent : (replace n).lower host a d = (replace n).lower host b d := rfl
theorem after_is_return_frame : (after n).lower host down 0 =
    .bind (down 0) (.bind (app .emit [.lit (basic n)]) (.var 1)) := rfl

inductive Paths | done | enter (rest : Paths) | branch (yes no : Paths)

def Body.paths (body : Body) (rest : Paths) : Paths := match body with
  | .next => .enter rest
  | .yieldTask | .num _ | .localVar _ | .load _ => rest
  | .emit v | .store _ v => v.paths rest
  | .bind a b | .plus a b => a.paths (b.paths rest)
  | .cond t y n => t.paths (.branch (y.paths rest) (n.paths rest))

inductive Walk : Paths → Nat → Bool → Prop where
  | stop : Walk p 0 false
  | done : Walk .done 0 true
  | enter : Walk rest n completed → Walk (.enter rest) (n+1) completed
  | yes : Walk a n c → Walk (.branch a b) n c
  | no : Walk b n c → Walk (.branch a b) n c

def exactCount : Paths → Option Nat
  | .done => some 0
  | .enter p => (exactCount p).map (·+1)
  | .branch a b => if exactCount a = exactCount b then exactCount a else none

def linear (body : Body) : Bool := exactCount (body.paths .done) == some 1
structure Patch where
  target : Nat
  priority : Nat
  reads : List Nat := []
  writes : List Nat := []
  around : Body
  self : Row := []
  requireLinear : Bool := false

def Body.own : Body → Row
  | .next | .num _ | .localVar _ => [] | .yieldTask => [.suspend] | .load _ => [.read]
  | .store _ v => .write :: v.own | .emit v => .emit :: v.own
  | .plus a b | .bind a b => a.own ++ b.own
  | .cond t a b => t.own ++ a.own ++ b.own

def Body.scoped (reads writes : List Nat) (depth : Nat) : Body → Bool
  | .next | .num _ | .yieldTask => true | .localVar i => i < depth
  | .load i => reads.contains i | .store i v => writes.contains i && v.scoped reads writes depth
  | .plus a b => a.scoped reads writes depth && b.scoped reads writes depth
  | .bind a b => a.scoped reads writes depth && b.scoped reads writes (depth+1)
  | .emit a => a.scoped reads writes depth
  | .cond a b c => a.scoped reads writes depth && b.scoped reads writes depth && c.scoped reads writes depth

structure Slots where
  reads : List Nat := []
  writes : List Nat := []
inductive Host
  | raw (term : Term) | node (id : Nat) (child : Host) (slots : Slots := {})
  | bind (rhs body : Host) | cond (test yes no : Host)

inductive Operand | data (expr : Term) | snapshot (expr : Term) | place (expr : Term)
def Operand.prepare : Operand → Term
  | .data t | .place t => t | .snapshot t => app .read [t]

def preparedCall (site : Nat) (count : Nat) : List Operand → Host
  | [] => .node site (.raw (.call (.var count) ((List.range count).reverse.map Term.var)))
  | arg :: rest => .bind (.raw (rename (fun i => i + count + 1) arg.prepare)) (preparedCall site (count+1) rest)

def Operand.isPlace : Operand → Bool | .place _ => true | _ => false
def indirectCallSites (outer inner : Nat) (callee : Term) (args : List Operand)
    (_ : (args.filter Operand.isPlace).length ≤ 1 := by decide) : Host :=
  .node outer (.bind (.raw callee) (preparedCall inner 0 args))

def Host.sites : Host → List (Nat × Slots)
  | .raw _ => [] | .node id body slots => (id,slots) :: body.sites
  | .bind a b => a.sites ++ b.sites | .cond a b c => a.sites ++ b.sites ++ c.sites

structure SourceDecl where
  modes : List Mode
  body : Host
abbrev Source := List SourceDecl

structure CallLayer where
  site : Nat
  actuals : Option (List Term) := none
  slots : Slots := {}

def callLayers (target index : Nat) (modes : List Mode) : List CallLayer → Source
  | [] => []
  | layer :: rest =>
    let downstream := if rest.isEmpty then target else index + 1
    let args := layer.actuals.getD ((List.range modes.length).map Term.var)
    ⟨modes, .node layer.site (.raw (app (.user downstream) args)) layer.slots⟩ ::
      callLayers target (index + 1) modes rest

def callSites (base : Source) (target : Fin base.length) (callerModes : List Mode)
    (outer : Nat) (args : List Term) (layers : List CallLayer) : Source :=
  let first := if layers.isEmpty then target.val else base.length + 1
  base ++ [⟨callerModes, .node outer (.raw (app (.user first) args))⟩] ++
    callLayers target.val (base.length + 1) (base[target].modes) layers
inductive Diag | missing (id : Nat) | ambiguous (id : Nat) | scope (id : Nat) | effect (id : Nat) | behavior (id : Nat) | tied
  deriving DecidableEq, Repr

def bindSite (s : Source) (p : Patch) (closed : Effect → Bool := fun _ => false) : Except Diag Patch :=
  match (s.flatMap (·.body.sites)).filter (·.1 == p.target) with
  | [] => .error (.missing p.target)
  | [(_,slots)] => if !(p.reads.all slots.reads.contains && p.writes.all slots.writes.contains && p.around.scoped p.reads p.writes 0) then .error (.scope p.target)
         else if p.requireLinear && !linear p.around then .error (.behavior p.target)
         else if p.around.own.all (fun e => decide (e ∈ p.self) && !closed e) then .ok p else .error (.effect p.target)
  | _ :: _ :: _ => .error (.ambiguous p.target)

theorem bind_independent (s : Source) (left right : List Patch) (closed : Effect → Bool) :
    (left ++ right).map (fun p => bindSite s p closed) = left.map (fun p => bindSite s p closed) ++ right.map (fun p => bindSite s p closed) := List.map_append ..

abbrev Code := (Nat → Nat) → Term
def shifted (ren : Nat → Nat) (depth : Nat) := fun i => depth + ren i
def chain : List Patch → Code → Code
  | [], down => down
  | p :: ps, down => fun ren => p.around.lower ren (fun depth => chain ps down (shifted ren depth)) 0

def Host.lower (patches : List Patch) : Host → Code
  | .raw term, ren => rename ren term
  | .node id body _, ren => chain (patches.filter (·.target == id)) (body.lower patches) ren
  | .bind a b, ren => .bind (a.lower patches ren) (b.lower patches (underBinder ren))
  | .cond a b c, ren => .cond (a.lower patches ren) (b.lower patches ren) (c.lower patches ren)

def splice (s : Source) (ps : List Patch) : Program := s.map fun decl =>
  ⟨decl.modes, decl.body.lower ps id⟩
def insertRank (p : Patch) : List Patch → List Patch
  | [] => [p] | q :: qs => if p.priority ≤ q.priority then p :: q :: qs else q :: insertRank p qs
def ordered (ps : List Patch) := ps.foldr insertRank []
def distinctRanks : List Patch → Bool
  | [] => true | p :: ps => !(ps.any (·.priority == p.priority)) && distinctRanks ps

theorem insert_commute (ne : a.priority ≠ b.priority) (ps : List Patch) :
    insertRank a (insertRank b ps) = insertRank b (insertRank a ps) := by
  induction ps with
  | nil => simp only [insertRank]; split <;> split <;> first | rfl | omega
  | cons p ps ih =>
    by_cases ha : a.priority ≤ p.priority <;> by_cases hb : b.priority ≤ p.priority <;>
      simp [insertRank,ha,hb] <;> (try split) <;> (try split) <;> first | rfl | omega | exact ih

theorem ordered_perm (perm : xs.Perm ys) (unique : (xs.map Patch.priority).Nodup) : ordered xs = ordered ys := by
  induction perm with
  | nil => rfl
  | cons p h ih => exact congrArg (insertRank p) (ih (List.nodup_cons.mp unique).2)
  | swap a b ps => apply insert_commute; intro eq; exact (List.nodup_cons.mp unique).1 (by simp [eq])
  | trans h k ih jh => exact (ih unique).trans (jh ((h.map Patch.priority).nodup_iff.mp unique))

theorem ranks_nodup (ps : List Patch) : distinctRanks ps = true ↔ (ps.map Patch.priority).Nodup := by
  induction ps with
  | nil => simp [distinctRanks]
  | cons p ps ih => simp [distinctRanks,ih,List.mem_map]
def weave (s : Source) (ps : List Patch) (closed : Effect → Bool := fun _ => false) : Except Diag Program := do
  let bound ← ps.mapM (fun p => bindSite s p closed)
  if !distinctRanks bound then throw .tied
  return splice s (ordered bound)

theorem unique_output (ha : weave s ps = .ok a) (hb : weave s ps = .ok b) : a = b := by
  rw [ha] at hb; cases hb; rfl

end Faux.B.W
