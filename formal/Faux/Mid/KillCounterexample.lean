import Faux.Mid.KillModel

/-!
# The old interface's counterexample and its rejection by the new contract

`exec/src/model.rs::write` trusts its separately supplied `ty`; it does not check
that the destination cell has that layout.  `Cell::assign` nevertheless succeeds
when the two body constructors differ, replacing the old body while retaining the
destination stamp.  The scalar `Store` rule in `mid/src/kill.rs` then misses the
old array's length fact.

The old `apply` below reproduces the former unchecked interface.  The current
`apply` rejects the same edit before changing the world.

The final example records why `Pop` killing only `Valid` on the removed last
member is sufficient under the design's conditional observation semantics:
after removal the witnessed member no longer resolves, so its `Len` fact is
vacuously true.  A separate `Push` example then shows that the unqualified
`kill_sound` statement is still false: pushing first makes a previously
unresolvable witnessed position resolve, so its formerly vacuous `Len` fact can
become false without being killed.
-/

namespace Faux.Mid

noncomputable section

/-- 旧接口：数组根可以被标量布局替换，忠实保留上一轮的反例语义。 -/
def oldApply (w : World) : Edit → Option World
  | .store p ty value => do
      let (newCell, next) ← makeCell? value ty w.clock
      updateAt w p fun old _ => some (old.assign newCell, next)
  | .put p key ty value => do
      let (newCell, next) ← makeCell? value ty w.clock
      updateAt w p fun old _ => do
        match old.body with
        | .map entries => some ({ old with body := .map (putEntry entries key newCell) }, next)
        | _ => none
  | .putRegistry p key ty value => do
      let (newCell, next) ← makeCell? value ty w.clock
      updateAt w p fun old _ => do
        match old.body with
        | .registryMap entries => some ({ old with body := .registryMap (putRegistryEntry entries key newCell) }, next)
        | _ => none
  | edit => apply w edit

/-- A resource root containing `[10]`; stamps 1 and 2 are below clock 2. -/
def mismatchWorld : World where
  roots := [(.resource "r", { stamp := 1, body := .array [{ stamp := 2, body := .scalar 10 }] })]
  clock := 2
  entities := []
  born := 0

/-- The root position, with no projections. -/
def mismatchPlace : Place := { root := .resource "r", path := [] }

/-- An old-interface write of an I32 value to the array root. -/
def mismatchEdit : Edit := .store mismatchPlace .scalar (.scalar 42)

/-- The old array length is one. -/
def mismatchFact : Fact := .at (.len 1) mismatchPlace

/-- `Cell::assign` keeps destination stamp 1 and replaces its array body by scalar 42. -/
def mismatchWorld' : World where
  roots := [(.resource "r", { stamp := 1, body := .scalar 42 })]
  clock := 3
  entities := []
  born := 0

theorem mismatch_apply : oldApply mismatchWorld mismatchEdit = some mismatchWorld' := by
  simp [oldApply, mismatchEdit, mismatchPlace, mismatchWorld, mismatchWorld', makeCell?, makeCell?Fuel,
    valueSize, layoutSize, updateAt, resolve, rootCell, rootCellEntries, resolveFrom,
    replaceRoot, updatePath,
    Cell.assign, assignGo, bodySize]

theorem mismatch_kept : killed mismatchEdit mismatchFact = false := by
  decide

/-- 新接口拒绝数组根到标量的替换。 -/
theorem mismatch_rejected : apply mismatchWorld mismatchEdit = none := by
  simp [apply, mismatchEdit, mismatchPlace, mismatchWorld, makeCell?, makeCell?Fuel,
    valueSize, layoutSize, updateAt, resolve, rootCell, rootCellEntries, resolveFrom,
    layoutMatches, layoutMatchesGo]

theorem mismatch_kept_unknown : killedWith unknownAlias mismatchEdit mismatchFact = false := by
  decide

theorem mismatch_holds_before : holds mismatchWorld mismatchFact := by
  intro cell resolved
  simp [mismatchPlace, mismatchWorld, resolve, rootCell,
    rootCellEntries, resolveFrom] at resolved
  subst cell
  rfl

theorem mismatch_not_holds_after : ¬ holds mismatchWorld' mismatchFact := by
  simp [holds, mismatchFact, mismatchPlace, mismatchWorld', resolve, rootCell,
    rootCellEntries, resolveFrom, bodyLength]

/-- All hypotheses of the requested `kill_sound` statement can hold while its
conclusion is false.  Consequently that unqualified statement is not provable
for the general `model.rs::write` API. -/
theorem kill_sound_counterexample :
    ∃ w w' : World, ∃ e : Edit, ∃ f : Fact,
      oldApply w e = some w' ∧ killed e f = false ∧ holds w f ∧ ¬ holds w' f := by
  exact ⟨mismatchWorld, mismatchWorld', mismatchEdit, mismatchFact,
    mismatch_apply, mismatch_kept, mismatch_holds_before, mismatch_not_holds_after⟩

/-- Even the maximally conservative alias does not repair this rule: the missing
length area is absent independently of alias uncertainty. -/
theorem kill_sound_counterexample_unknown_alias :
    ∃ w w' : World, ∃ e : Edit, ∃ f : Fact,
      oldApply w e = some w' ∧ killedWith unknownAlias e f = false ∧
        holds w f ∧ ¬ holds w' f := by
  exact ⟨mismatchWorld, mismatchWorld', mismatchEdit, mismatchFact,
    mismatch_apply, mismatch_kept_unknown, mismatch_holds_before, mismatch_not_holds_after⟩

/-- Pop 示例：末元素是数组 `[10]`，其 witnessed 位置在弹出后失效。 -/
def popWorld : World where
  roots := [(.resource "r", { stamp := 1, body := .array [
    { stamp := 2, body := .array [{ stamp := 3, body := .scalar 10 }] }] })]
  clock := 3
  entities := []
  born := 0

def popPlace : Place := { root := .resource "r", path := [] }

def popChildPlace : Place :=
  { root := .resource "r", path := [(.index 0, 2)] }

def popEdit : Edit := .pop popPlace 1

def popFact : Fact := .at (.len 1) popChildPlace

def popWorld' : World where
  roots := [(.resource "r", { stamp := 1, body := .array [] })]
  clock := 3
  entities := []
  born := 0

theorem pop_apply : apply popWorld popEdit = some popWorld' := by
  simp [apply, popEdit, popPlace, popWorld, popWorld', updateAt, resolve,
    rootCell, rootCellEntries, resolveFrom, replaceRoot, updatePath]

theorem pop_kept : killed popEdit popFact = false := by
  decide

theorem pop_kept_unknown : killedWith unknownAlias popEdit popFact = false := by
  decide

theorem pop_holds_before : holds popWorld popFact := by
  intro cell resolved
  simp [popWorld, popChildPlace, resolve, rootCell, rootCellEntries,
    resolveFrom, Cell.child, Body.child] at resolved
  subst cell
  rfl

theorem pop_holds_after : holds popWorld' popFact := by
  intro cell resolved
  simp [popChildPlace, popWorld', resolve, rootCell, rootCellEntries,
    resolveFrom, Cell.child, Body.child] at resolved

/-- 新语义下 Pop 不是反例：杀死集没有杀这条 Len，但它在编辑后空真成立。 -/
theorem pop_len_is_vacuously_preserved :
    apply popWorld popEdit = some popWorld' ∧ killed popEdit popFact = false ∧
      holds popWorld popFact ∧ holds popWorld' popFact := by
  exact ⟨pop_apply, pop_kept, pop_holds_before, pop_holds_after⟩

/-- Push 反例：空数组根，clock 为 1；新元素将获得见证号 2。 -/
def pushWorld : World where
  roots := [(.resource "r", { stamp := 1, body := .array [] })]
  clock := 1
  entities := []
  born := 0

def pushChildPlace : Place :=
  { root := .resource "r", path := [(.index 0, 2)] }

def pushEdit : Edit := .push { root := .resource "r", path := [] } .scalar (.scalar 42)

def pushFact : Fact := .at (.len 0) pushChildPlace

def pushWorld' : World where
  roots := [(.resource "r", { stamp := 1, body := .array [
    { stamp := 2, body := .scalar 42 }] })]
  clock := 2
  entities := []
  born := 0

theorem push_apply : apply pushWorld pushEdit = some pushWorld' := by
  simp [apply, pushEdit, pushWorld, pushWorld', makeCell?, makeCell?Fuel,
    valueSize, layoutSize, updateAt, resolve, rootCell, rootCellEntries,
    resolveFrom, replaceRoot, updatePath]

theorem push_kept : killed pushEdit pushFact = false := by
  decide

theorem push_holds_before : holds pushWorld pushFact := by
  intro cell resolved
  simp [pushChildPlace, pushWorld, resolve, rootCell, rootCellEntries,
    resolveFrom, Cell.child, Body.child] at resolved

theorem push_not_holds_after : ¬ holds pushWorld' pushFact := by
  intro h
  have resolved : resolve pushWorld' pushChildPlace =
      some { stamp := 2, body := .scalar 42 } := by
    simp [pushChildPlace, pushWorld', resolve, rootCell, rootCellEntries,
      resolveFrom, Cell.child, Body.child]
  have observed := h { stamp := 2, body := .scalar 42 } resolved
  simp [bodyLength] at observed

/-- 条件事实在无效位置上空真；Push 首次建立该位置后，Len 0 变为假，
且杀死集没有覆盖这个新成员，因此原样的 kill_sound 仍不可证。 -/
theorem kill_sound_counterexample_push :
    ∃ w w' : World, ∃ e : Edit, ∃ f : Fact,
      apply w e = some w' ∧ killed e f = false ∧ holds w f ∧ ¬ holds w' f := by
  exact ⟨pushWorld, pushWorld', pushEdit, pushFact,
    push_apply, push_kept, push_holds_before, push_not_holds_after⟩

/-- The `Push` counterexample above is excluded by the `issued` premise:
its projected witness 2 has not been issued when the allocation clock is 1. -/
theorem push_not_issued : ¬ issued pushWorld pushFact := by
  simp [issued, pushFact, pushChildPlace, pushWorld, rootIssued]

/-- If a broad alias contains every exact hit, a fact kept by the broad kill set
is also kept by the exact kill set.  This is the valid conservative-alias part of
the requested result; it does not assert the false unqualified soundness theorem. -/
theorem killed_false_of_conservative {broad : Alias} (h : Refines broad exactAlias)
    (edit : Edit) (fact : Fact) (keep : killedWith broad edit fact = false) :
    killed edit fact = false := by
  cases hit : killed edit fact with
  | false => rfl
  | true =>
      have broadHit := killedWith_mono h edit fact hit
      simp [keep] at broadHit

/-- An earlier `updateAt` mistakenly rebuilt from the resolved target instead
of the original root.  This is the mechanically checked regression witness. -/
def buggyUpdateAt (w : World) (p : Place) (f : Cell → Nat → Option (Cell × Nat)) : Option World :=
  match resolve w p with
  | none => none
  | some cell => do
      let (newCell, next) ← f cell w.clock
      let w ← replaceRoot w p.root (updatePath cell p.path newCell)
      some { w with clock := next }

def buggyStore (w : World) (p : Place) (ty : Layout) (value : Value) : Option World := do
  let (newCell, next) ← makeCell? value ty w.clock
  buggyUpdateAt w p fun old _ => do
    if !layoutMatches old.body ty then none
    else some (old.assign newCell, next)

def truncationWorld : World where
  roots := [(.resource "r", { stamp := 1, body := .array [
    { stamp := 1, body := .scalar 0 }] })]
  clock := 1
  entities := []
  born := 0

def truncationPlace : Place := { root := .resource "r", path := [(.index 0, 1)] }

def truncationFact : Fact := .at (.len 1) { root := .resource "r", path := [] }

def truncationWorld' : World where
  roots := [(.resource "r", { stamp := 1, body := .scalar 0 })]
  clock := 2
  entities := []
  born := 0

def truncationFixedWorld' : World where
  roots := [(.resource "r", { stamp := 1, body := .array [
    { stamp := 1, body := .scalar 42 }] })]
  clock := 2
  entities := []
  born := 0

theorem truncation_fixed_apply : apply truncationWorld
    (.store truncationPlace .scalar (.scalar 42)) = some truncationFixedWorld' := by
  simp [apply, truncationWorld, truncationFixedWorld', truncationPlace, makeCell?,
    makeCell?Fuel, valueSize, layoutSize, updateAt, resolve, rootCell, rootCellEntries,
    resolveFrom, replaceRoot, updatePath, updateDirect, Cell.assign, assignGo,
    bodySize, layoutMatches, layoutMatchesGo, Cell.child, Body.child]

theorem truncation_buggy_apply : buggyStore truncationWorld truncationPlace .scalar (.scalar 42) =
    some truncationWorld' := by
  simp [buggyStore, buggyUpdateAt, truncationWorld, truncationWorld', truncationPlace,
    makeCell?, makeCell?Fuel, valueSize, layoutSize, updateAt, resolve, rootCell,
    rootCellEntries, resolveFrom, replaceRoot, updatePath, Cell.assign, assignGo,
    bodySize, layoutMatches, layoutMatchesGo, Cell.child, Body.child]

theorem truncation_kept : killed (.store truncationPlace .scalar (.scalar 42)) truncationFact = false := by
  decide

theorem truncation_issued : issued truncationWorld truncationFact := by
  simp [issued, truncationWorld, truncationFact, rootIssued]

theorem truncation_holds_before : holds truncationWorld truncationFact := by
  intro cell resolved
  simp [truncationWorld, truncationFact, resolve, rootCell, rootCellEntries, resolveFrom] at resolved
  subst cell
  rfl

theorem truncation_not_holds_after : ¬ holds truncationWorld' truncationFact := by
  simp [holds, truncationWorld', truncationFact, resolve, rootCell, rootCellEntries,
    resolveFrom, bodyLength]

theorem kill_sound_counterexample_updateAt :
    ∃ (w w' : World) (p : Place) (ty : Layout) (value : Value) (f : Fact),
      buggyStore w p ty value = some w' ∧ killed (.store p ty value) f = false ∧
      issued w f ∧ holds w f ∧ ¬ holds w' f := by
  refine ⟨truncationWorld, truncationWorld', truncationPlace, .scalar, .scalar 42,
    truncationFact, ?_, truncation_kept, truncation_issued, truncation_holds_before,
    truncation_not_holds_after⟩
  exact truncation_buggy_apply

end

end Faux.Mid
