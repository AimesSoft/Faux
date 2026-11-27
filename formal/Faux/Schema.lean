import Faux.Value

namespace Faux

inductive Ty where
  | basic
  | product (fields : List (String × Ty))
  | sum (arms : List (String × Ty))
  | family (member : Ty)
  | sequence (member : Ty)

def SameValue (left right : Val) : Prop := ∀ addr, header left addr = header right addr

inductive HasType : Val → Ty → Prop where
  | basic (num : Nat) : HasType (Faux.basic num) .basic
  | product {fields : List (String × Ty)} {items : List (String × Val)}
      (distinct : (fields.map Prod.fst).Nodup)
      (names : items.map Prod.fst = fields.map Prod.fst)
      (typed : ∀ name val ty, (name, val) ∈ items → (name, ty) ∈ fields → HasType val ty) :
      HasType (Faux.product items) (.product fields)
  | arm {arms : List (String × Ty)} (distinct : (arms.map Prod.fst).Nodup) (member : (tag, ty) ∈ arms)
      (payload : HasType value ty) : HasType (variant tag value) (.sum arms)
  | sequence (members : ∀ value ∈ items, HasType value ty) : HasType (Faux.sequence items) (.sequence ty)
  | family {items : List (Nat × Val)} (distinct : (items.map Prod.fst).Nodup)
      (members : ∀ item ∈ items, HasType item.2 ty) : HasType (Faux.family items) (.family ty)
  | equivalent (typed : HasType val ty) (same : SameValue val other) : HasType other ty

inductive Component : Ty → Step → Ty → Prop where
  | field : (name, child) ∈ fields → Component (.product fields) (.field name) child
  | arm : (name, child) ∈ arms → Component (.sum arms) (.arm name) child
  | index : Component (.sequence child) (.idx index) child
  | key : Component (.family child) (.key key) child

inductive PathType : Ty → Path → Ty → Prop where
  | root : PathType ty [] ty
  | down : Component ty step mid → PathType mid rest child → PathType ty (step :: rest) child

inductive LegalAction : Ty → Action → Prop where
  | assign : HasType value ty → LegalAction ty (.assign value)
  | overwriteSeq : HasType value ty → LegalAction (.sequence ty) (.overwriteSeq index value)
  | append : HasType value ty → LegalAction (.sequence ty) (.append value)
  | insertSeq : HasType value ty → LegalAction (.sequence ty) (.insertSeq index value)
  | eraseSeq : LegalAction (.sequence ty) (.eraseSeq index)
  | replaceSeq : (∀ value ∈ items, HasType value ty) → LegalAction (.sequence ty) (.replaceSeq items)
  | overwriteKey : HasType value ty → LegalAction (.family ty) (.overwriteKey key value)
  | insertKey : HasType value ty → LegalAction (.family ty) (.insertKey key value)
  | eraseKey : LegalAction (.family ty) (.eraseKey key)
  | replaceKeys : (items.map Prod.fst).Nodup → (∀ item ∈ items, HasType item.2 ty) →
      LegalAction (.family ty) (.replaceKeys items)
  | setTag : (arms.map Prod.fst).Nodup → (tag, child) ∈ arms → HasType payload child →
      LegalAction (.sum arms) (.setTag tag payload)

def LegalEdit (ty : Ty) (edit : Edit) := ∃ child, PathType ty edit.target child ∧ LegalAction child edit.action

theorem graft_root (old new : Val) : graft [] old new = new := by
  simp [graft, strip, under]

theorem root_replace_typed (before : HasType old ty) (operand : HasType new ty)
    (compiler : ∀ patch, compileEdit edit old = some patch → patch = replace [] new) :
    HasType (transition old edit).value ty := by
  cases compiled : compileEdit edit old with
  | none => simpa [transition, compiled] using before
  | some patch => simpa [transition, compiled, compiler patch compiled, Patch.finish, replace, graft_root] using operand

theorem root_assign_typed (before : HasType old ty) (operand : HasType new ty) :
    HasType (transition old ⟨[], .assign new⟩).value ty := by
  apply root_replace_typed before operand
  intro patch ok; cases cell : header old [] <;> simp [compileEdit, cell] at ok; exact ok.symm

theorem root_seq_replace_typed (before : HasType old (.sequence ty)) (members : ∀ v ∈ items, HasType v ty) :
    HasType (transition old ⟨[], .replaceSeq items⟩).value (.sequence ty) := by
  apply root_replace_typed before (.sequence members)
  intro patch ok; cases h : header old [] <;> simp [compileEdit, h] at ok
  rename_i cell; cases cell <;> simp_all

theorem root_keys_replace_typed (before : HasType old (.family ty)) (distinct : (items.map Prod.fst).Nodup)
    (members : ∀ item ∈ items, HasType item.2 ty) :
    HasType (transition old ⟨[], .replaceKeys items⟩).value (.family ty) := by
  apply root_replace_typed before (.family distinct members)
  intro patch ok; cases h : header old [] <;> simp [compileEdit, h] at ok
  rename_i cell; cases cell <;> simp_all

theorem root_tag_typed (before : HasType old (.sum arms)) (distinct : (arms.map Prod.fst).Nodup)
    (member : (tag, child) ∈ arms) (payload : HasType val child) :
    HasType (transition old ⟨[], .setTag tag val⟩).value (.sum arms) := by
  apply root_replace_typed before (.arm distinct member payload)
  intro patch ok; cases h : header old [] <;> simp [compileEdit, h] at ok
  rename_i cell; cases cell <;> simp_all

-- Open: HasType old ty → LegalEdit ty edit → HasType (transition old edit).value ty.
end Faux
