import Faux.Core.Verify
import Faux.Core.Loaded

namespace Faux.Core

theorem wovenLayer_bodyApi_same {patch : Patch} {target : Interface}
    (same : target.params.map (fun slot => {slot with defaultRoot := none}) =
      patch.api.params.map (fun slot => {slot with defaultRoot := none})) :
    (patch.wovenLayer target).bodyApi = patch.bodyApi := by
  cases patch.advice <;> simp_all [Patch.wovenLayer, Patch.bodyApi]

theorem wovenLayer_check_same {patch : Patch} {target : Interface}
    (same : target.params.map (fun slot => {slot with defaultRoot := none}) =
      patch.api.params.map (fun slot => {slot with defaultRoot := none})) :
    checkLayerBody declarations domains (patch.wovenLayer target) =
      checkLayerBody declarations domains patch := by
  have api := wovenLayer_bodyApi_same same
  unfold checkLayerBody
  have body : (patch.wovenLayer target).body = patch.body := rfl
  rw [body]
  split
  · rw [api]
    rfl
  · rfl

theorem compatibleWindow_empty_target {old : List Slot}
    (compatible : compatibleWindow old [] = true) : old = [] := by
  cases old with
  | nil => rfl
  | cons slot rest => simp [compatibleWindow] at compatible

theorem wovenLayer_checked_noParams {patch : Patch} {target : Interface}
    (empty : target.params = []) (compatible : compatibleWindow patch.api.params target.params = true)
    (checked : checkLayerBody declarations domains patch = .ok ()) :
    checkLayerBody declarations domains (patch.wovenLayer target) = .ok () := by
  rw [empty] at compatible
  rw [wovenLayer_check_same (by rw [empty, compatibleWindow_empty_target compatible])]
  exact checked

theorem weaveLayers_map {target : Interface}
    (anchorOK : anchorApi declarations anchor = .ok target)
    (woven : weaveLayers declarations anchor sorted = .ok layers) :
    layers = (sorted.filter (·.target == anchor)).map (·.wovenLayer target) := by
  have mapping : ∀ patches : List Patch,
      (patches.mapM fun patch => do
        return patch.wovenLayer (← anchorApi declarations anchor)) =
      .ok (patches.map (·.wovenLayer target)) := by
    simp only [anchorOK, Bind.bind, Except.bind, pure, Except.pure]
    intro patches
    induction patches with
    | nil => rfl
    | cons patch rest ih =>
      simp [List.mapM_cons, Bind.bind, Except.bind, pure, Except.pure, ih]
  rw [weaveLayers, mapping] at woven
  exact (Except.ok.inj woven).symm

theorem weaveLayers_checked_noParams {target : Interface}
    (anchorOK : anchorApi declarations anchor = .ok target) (empty : target.params = [])
    (checked : ∀ patch ∈ sorted.filter (·.target == anchor),
      compatibleWindow patch.api.params target.params = true ∧
      checkLayerBody declarations domains patch = .ok ())
    (woven : weaveLayers declarations anchor sorted = .ok layers) :
    ∀ layer ∈ layers, checkLayerBody declarations domains layer = .ok () := by
  rw [weaveLayers_map anchorOK woven]
  intro layer member
  obtain ⟨patch, incoming, rfl⟩ := List.mem_map.mp member
  exact wovenLayer_checked_noParams empty (checked patch incoming).1 (checked patch incoming).2

theorem verify_same_declarations {before after : Program} (same : before.ds = after.ds) :
    verify artifacts before = verify artifacts after := by
  unfold verify checkAdvice
  simp only [same]

theorem weaveCode_same_declarations (woven : weaveCode shapes patches active = .ok program) :
    program.ds = shapes.ds := by
  unfold weaveCode at woven
  cases input : checkWeaveInputs shapes patches active with
  | error message => simp [input, Bind.bind, Except.bind] at woven
  | ok sorted =>
    cases built : weaveRegions shapes.ds sorted active with
    | error message => simp [input, built, Bind.bind, Except.bind] at woven
    | ok regions =>
      simp [input, built, Bind.bind, Except.bind, pure, Except.pure] at woven
      subst program
      rfl

theorem weaveCode_verify_eq (woven : weaveCode shapes patches active = .ok program) :
    verify artifacts program = verify artifacts shapes :=
  verify_same_declarations (weaveCode_same_declarations woven)

theorem link_verify_eq (shaped : linkShapes artifacts = .ok shapes) (woven : link artifacts = .ok program) :
    verify artifacts program = verify artifacts shapes := by
  unfold link at woven
  rw [shaped] at woven
  exact weaveCode_verify_eq woven

theorem adjustValue_layers_perm {left right : List Patch} (permuted : left.Perm right) (ty : Ty) (value : Faux.Val) :
    adjustValue (left.filterMap modifier) ty value = adjustValue (right.filterMap modifier) ty value := by
  have mods := permuted.filterMap modifier
  have empty : (left.filterMap modifier).isEmpty = (right.filterMap modifier).isEmpty := by
    cases first : left.filterMap modifier <;> cases second : right.filterMap modifier <;>
      simp_all [List.perm_nil, List.nil_perm]
  unfold adjustValue
  rw [empty]
  split
  · rfl
  · simp only [Faux.Sugar.modify_perm mods]

private theorem forM_checked_member {items : List α} {check : α → Check Unit}
    (accepted : items.forM check = .ok ()) (member : item ∈ items) : check item = .ok () := by
  induction items with
  | nil => simp at member
  | cons first rest ih =>
    change (check first >>= fun _ => rest.forM check) = .ok () at accepted
    cases initial : check first with
    | error message => simp [initial, Bind.bind, Except.bind] at accepted
    | ok result =>
      cases result
      rcases List.mem_cons.mp member with rfl | later
      · exact initial
      · apply ih _ later
        simpa [initial, Bind.bind, Except.bind] using accepted

theorem checkWeaveInputs_patch_checked (accepted : checkWeaveInputs shapes patches active = .ok sorted)
    (member : patch ∈ sorted) : checkPatch shapes patch = .ok () := by
  unfold checkWeaveInputs at accepted
  cases fallbacks : (fallbackTrees shapes.ds).forM (fun (target,tree) => checkFallbackBody shapes target tree) with
  | error message => simp [fallbacks, Bind.bind, Except.bind] at accepted
  | ok result =>
    cases declarations : checkWeaveDecls shapes active with
    | error message => simp [fallbacks, declarations, Bind.bind, Except.bind] at accepted
    | ok done_ =>
      cases order : topo Patch.id Patch.after patches with
      | error message => simp [fallbacks, declarations, order, Bind.bind, Except.bind] at accepted
      | ok ordered =>
        cases checked : ordered.forM (checkPatch shapes) with
        | error message => simp [fallbacks, declarations, order, checked, Bind.bind, Except.bind] at accepted
        | ok done_ =>
          simp [fallbacks, declarations, order, checked, Bind.bind, Except.bind, pure, Except.pure] at accepted
          subst sorted
          exact forM_checked_member checked member

theorem checkPatch_window {target : Interface}
    (anchorOK : anchorApi shapes.ds patch.target = .ok target) (accepted : checkPatch shapes patch = .ok ()) :
    compatibleWindow patch.api.params target.params = true ∧
    (target.result == patch.api.result) = true ∧
    patch.api.captures.all (fun used => target.captures.any (captureFits · used)) = true ∧
    checkLayerBody shapes.ds shapes.domains patch = .ok () := by
  by_cases compatible : (compatibleWindow patch.api.params target.params && target.result == patch.api.result &&
      patch.api.captures.all (fun used => target.captures.any (captureFits · used))) = true
  · have body : checkLayerBody shapes.ds shapes.domains patch = .ok () := by
      simpa [checkPatch, anchorOK, require, compatible, Bind.bind, Except.bind, pure, Except.pure] using accepted
    simp_all [Bool.and_eq_true]
  · simp [checkPatch, anchorOK, require, compatible, Bind.bind, Except.bind, throw] at accepted

theorem weaveLayers_checked_sameParams {target : Interface}
    (accepted : checkWeaveInputs shapes patches active = .ok sorted)
    (anchorOK : anchorApi shapes.ds anchor = .ok target)
    (same : ∀ patch ∈ sorted.filter (·.target == anchor),
      target.params.map (fun slot => {slot with defaultRoot := none}) =
      patch.api.params.map (fun slot => {slot with defaultRoot := none}))
    (woven : weaveLayers shapes.ds anchor sorted = .ok layers) :
    ∀ layer ∈ layers, checkLayerBody shapes.ds shapes.domains layer = .ok () := by
  rw [weaveLayers_map anchorOK woven]
  intro layer membership
  obtain ⟨patch, incoming, rfl⟩ := List.mem_map.mp membership
  obtain ⟨source, _⟩ := List.mem_filter.mp incoming
  have checked := checkWeaveInputs_patch_checked accepted source
  unfold checkPatch at checked
  cases found : anchorApi shapes.ds patch.target with
  | error message => simp [found, Bind.bind, Except.bind] at checked
  | ok ownTarget =>
    rw [wovenLayer_check_same (same patch incoming)]
    exact (checkPatch_window found checked).2.2.2

theorem weaveLayers_checked_emptyWindow {target : Interface}
    (accepted : checkWeaveInputs shapes patches active = .ok sorted)
    (anchorOK : anchorApi shapes.ds anchor = .ok target) (empty : target.params = [])
    (woven : weaveLayers shapes.ds anchor sorted = .ok layers) :
    ∀ layer ∈ layers, checkLayerBody shapes.ds shapes.domains layer = .ok () := by
  apply weaveLayers_checked_noParams anchorOK empty _ woven
  intro patch member
  obtain ⟨source, sameAnchor⟩ := List.mem_filter.mp member
  have targetEq : patch.target = anchor := by
    generalize patch.target = origin at sameAnchor ⊢
    cases origin with
    | mk decl key =>
      cases anchor with
      | mk otherDecl otherKey =>
        cases decl with
        | mk pkg name =>
          cases otherDecl with
          | mk otherPkg otherName =>
            change ((pkg == otherPkg && name == otherName) && key == otherKey) = true at sameAnchor
            simpa [Bool.and_eq_true] using sameAnchor
  have window := checkPatch_window (targetEq ▸ anchorOK) (checkWeaveInputs_patch_checked accepted source)
  exact ⟨window.1,window.2.2.2⟩

theorem anchorApi_entry (found : lookup declarations owner = .ok decl)
    (entry : (decl.body.isSome || decl.kind == .function || decl.kind == .constant) = true) :
    anchorApi declarations ⟨owner,"$entry"⟩ = .ok {decl.api with captures := decl.api.params} := by
  simp [anchorApi, found, entry, require, Bind.bind, Except.bind, pure, Except.pure]

theorem anchorNodeApi_apply (operation : node.op = .apply plan) (access : node.access = .value)
    (found : lookup declarations plan.target = .ok callee) :
    anchorNodeApi declarations node captures = .ok { (callee.instanceFor plan).api with captures } := by
  simp [anchorNodeApi, operation, access, found, require, Bind.bind, Except.bind, pure, Except.pure] <;> rfl

theorem anchorNodeApi_expression (ordinary : ∀ plan, node.op ≠ .apply plan) (access : node.access = .value) :
    anchorNodeApi declarations node captures = .ok {result := node.ty,captures} := by
  cases operation : node.op <;>
    simp [anchorNodeApi, operation, access, require, Bind.bind, Except.bind, pure, Except.pure] at * <;> rfl

theorem weaveCode_fallback_checked (woven : weaveCode shapes patches active = .ok program)
    (member : (target,tree) ∈ fallbackTrees program.ds) : checkFallbackBody shapes target tree = .ok () := by
  rw [weaveCode_same_declarations woven] at member
  unfold weaveCode checkWeaveInputs at woven
  cases checked : (fallbackTrees shapes.ds).forM (fun (target, tree) => checkFallbackBody shapes target tree) with
  | error message => simp [checked, Bind.bind, Except.bind] at woven
  | ok result =>
    cases result
    exact forM_checked_member (item := (target,tree)) checked member

theorem weaveCode_fallback_forest (woven : weaveCode shapes patches active = .ok program)
    (member : (target,tree) ∈ fallbackTrees program.ds) :
    ∃ domain, shapes.domains.lookup tree.decl.pkg = some domain ∧
      checkForest program.ds tree.decl (tree.api target) false tree.body.nodes tree.body.root domain = .ok () := by
  have checked := weaveCode_fallback_checked woven member
  unfold checkFallbackBody at checked
  cases found : shapes.domains.lookup tree.decl.pkg with
  | none => simp [found, need, Bind.bind, Except.bind] at checked
  | some domain =>
    refine ⟨domain, rfl, ?_⟩
    rw [weaveCode_same_declarations woven]
    cases forest : checkForest shapes.ds tree.decl (tree.api target) false tree.body.nodes tree.body.root domain with
    | error message => simp [found, forest, need, Bind.bind, Except.bind] at checked
    | ok result => cases result; rfl

theorem VariantFallback.bindPayload_keys (tree : VariantFallback) (target : Id) (parts : List Faux.Val)
    (arity : parts.length = tree.payload.length) :
    (tree.bindPayload parts).map Prod.fst = (tree.api target).params.map Slot.key := by
  have keys : ∀ (slots : List (Option Slot)) (values : List Faux.Val), values.length = slots.length →
      ((slots.zip values).filterMap fun (slot,part) => slot.map (fun spec => (spec.key,Datum.val part))).map Prod.fst =
      (slots.filterMap id).map Slot.key := by
    intro slots
    induction slots with
    | nil => simp
    | cons slot tail ih =>
      intro values count
      cases values with
      | nil => simp at count
      | cons value rest =>
        have smaller : rest.length = tail.length := Nat.succ.inj count
        cases slot <;> simp [ih rest smaller]
  exact keys tree.payload parts arity

end Faux.Core
