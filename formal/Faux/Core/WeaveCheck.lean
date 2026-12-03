import Faux.Core.Verify
import Faux.Core.Loaded

namespace Faux.Core
private def Refines (left right : Check α) := ∀ value, left = .ok value → right = .ok value
private theorem same (left : Check α) : Refines left left := fun _ found => found
private theorem bindRef {left right : Check α} {before after : α → Check β} (first : Refines left right)
    (next : ∀ value, Refines (before value) (after value)) : Refines (left >>= before) (right >>= after) := by
  intro result accepted
  cases found : left with
  | error message => simp [found, Bind.bind, Except.bind] at accepted
  | ok value => simpa [first value found, Bind.bind, Except.bind] using next value result (by simpa [found, Bind.bind, Except.bind] using accepted)
private theorem loopRef {before after : α → β → Check (ForInStep β)} (items : List α) (initial : β)
    (step : ∀ item acc, Refines (before item acc) (after item acc)) : Refines (forIn items initial before) (forIn items initial after) := by
  induction items generalizing initial with
  | nil => apply same
  | cons item rest ih =>
    simp only [List.forIn_cons]
    apply bindRef (step item initial)
    intro action
    cases action with
    | done => apply same
    | yield => apply ih
private theorem mapRef (change : Refines left right) (message : String → String) :
    Refines (left.mapError message) (right.mapError message) := by
  intro result accepted
  cases found : left with
  | error err => simp [found, Except.mapError] at accepted
  | ok val => simpa [change val found, Except.mapError] using (show val = result by simpa [found, Except.mapError] using accepted)
section
attribute [local irreducible] Refines
private theorem forestRef (id : Faux.Core.Id) (declarations : List Decl) (assumptions : List Proof)
    (checks : ∀ node kids, Refines (before node kids) (after node kids))
    (moves : ∀ node key, Refines (old node key) (fresh node key)) :
    Refines (checkForestWith id result defaults nodes main before old declarations assumptions)
      (checkForestWith id result defaults nodes main after fresh declarations assumptions) := by
  unfold checkForestWith
  cases main <;> dsimp only
  all_goals repeat' first | (with_reducible apply same) | (with_reducible apply checks) | (with_reducible apply moves) | (with_reducible apply mapRef) | (with_reducible apply loopRef) | (with_reducible apply bindRef) | (intro x) | split

end

def ScopeExtends (old fresh : List Slot) : Prop :=
  ∀ key slot, old.find? (·.key == key) = some slot → fresh.find? (·.key == key) = some slot

def TableExtends (old fresh : ScopeTable) : Prop :=
  ∀ key, ScopeExtends ((old.lookup key).getD []) ((fresh.lookup key).getD [])

theorem ScopeExtends.locals (extends_ : ScopeExtends old fresh) (bindings : List Slot) :
    ScopeExtends (bindings ++ old) (bindings ++ fresh) := by
  intro key slot found
  simp only [List.find?_append] at *
  cases first : bindings.find? (·.key == key) with
  | none => simpa [first] using extends_ key slot (by simpa [first] using found)
  | some value => simpa [first] using found

theorem TableExtends.cons (tables : TableExtends old fresh) (scopes : ScopeExtends before after) (node : String) :
    TableExtends ((node,before) :: old) ((node,after) :: fresh) := by
  intro key
  by_cases same : key = node
  · subst key; simpa using scopes
  · have different : (key == node) = false := by simpa using same
    simpa [List.lookup_cons,different] using tables key

theorem spreadScopes_extends (roots : TableExtends old fresh) :
    TableExtends (spreadScopes ds nodes storage old) (spreadScopes ds nodes storage fresh) := by
  apply List.foldl_rel roots
  intro node _ left right tables
  apply List.foldl_rel tables
  intro item _ _ _ current
  exact current.cons ((tables node.key).locals _) item.1.child

theorem resolveSlots_extends (window : ScopeExtends old fresh) (keys : List String)
    (accepted : resolveSlots old keys = .ok slots) : resolveSlots fresh keys = .ok slots := by
  induction keys generalizing slots with
  | nil => exact accepted
  | cons key rest ih =>
    cases found : old.find? (·.key == key) with
    | none => simp [resolveSlots, found, need, Bind.bind, Except.bind] at accepted
    | some slot =>
      cases tail : resolveSlots old rest with
      | error message => simp [resolveSlots, found, need, tail, Bind.bind, Except.bind] at accepted
      | ok remaining =>
        simpa [resolveSlots, window key slot found, need, ih tail, Bind.bind, Except.bind, pure, Except.pure] using
          (show Except.ok (ε := String) (slot :: remaining) = .ok slots from by
            simpa [resolveSlots, found, need, tail, Bind.bind, Except.bind, pure, Except.pure] using accepted)

theorem checkNode_extends (params : ScopeExtends old.params fresh.params) (env : ScopeExtends before after)
    (result : old.result = fresh.result) (accepted : checkNode ds old before patch node kids domain
      types assumptions = .ok ()) :
    checkNode ds fresh after patch node kids domain types assumptions = .ok () := by
  cases bound : nodeBindings old.params before node.op with
  | error message => simp [checkNode, bound, Bind.bind, Except.bind] at accepted
  | ok slots =>
    have same : nodeBindings fresh.params after node.op = .ok slots := by
      generalize opEq : node.op = op at bound ⊢
      cases op <;> first | exact bound | exact resolveSlots_extends env _ bound | exact resolveSlots_extends params _ bound
    simpa [checkNode, same, bound, result, Bind.bind, Except.bind] using accepted

private theorem defaultScopes_none (params earlier : List Slot) (roots : ScopeTable)
    (cleared : ∀ slot ∈ params, slot.defaultRoot = none) : defaultScopes earlier roots params = roots := by
  induction params generalizing earlier with
  | nil => rfl
  | cons first rest ih =>
    simp [defaultScopes, cleared first (by simp), ih _ (fun slot member => cleared slot (by simp [member]))]

theorem forestScopes_extends (root : ScopeExtends (old.params ++ old.captures) (fresh.params ++ fresh.captures))
    (before : ∀ slot ∈ old.params, slot.defaultRoot = none) (after : ∀ slot ∈ fresh.params, slot.defaultRoot = none) :
    TableExtends (forestScopes old nodes main storage ds) (forestScopes fresh nodes main storage ds) := by
  unfold forestScopes
  rw [defaultScopes_none _ _ _ before, defaultScopes_none _ _ _ after]
  apply spreadScopes_extends
  have empty : TableExtends [] [] := fun _ _ _ found => found
  cases main with
  | none => exact empty
  | some key => exact empty.cons root key

theorem checkForest_extends (params : ScopeExtends old.params fresh.params)
    (root : ScopeExtends (old.params ++ old.captures) (fresh.params ++ fresh.captures))
    (before : ∀ slot ∈ old.params, slot.defaultRoot = none) (after : ∀ slot ∈ fresh.params, slot.defaultRoot = none)
    (result : old.result = fresh.result) (accepted : checkForest ds owner old patch nodes main domain
      (types := types) (assumptions := assumptions) = .ok ()) :
    checkForest ds owner fresh patch nodes main domain (types := types) (assumptions := assumptions) = .ok () := by
  have cleared (slots : List Slot) (h : ∀ slot ∈ slots, slot.defaultRoot = none) :
      (slots.filterMap fun slot => slot.defaultRoot.map (·,slot.ty)) = [] := by
    apply List.filterMap_eq_nil_iff.mpr
    intro slot member
    simp [h slot member]
  -- 两边只在默认值表与结果类型上不同，先把它们归一，再对剩下的渐进展开。
  simp only [checkForest, cleared _ before, cleared _ after, result] at accepted ⊢
  apply forestRef owner ds assumptions _ _ () accepted
  · intro node kids value ok
    cases value
    exact checkNode_extends params (forestScopes_extends root before after node.key) result ok (ds := ds)
      (assumptions := assumptions)
  · intro node key slot found
    have extends_ := forestScopes_extends (nodes := nodes) (main := main) (ds := ds) (storage := true) root before after node
    generalize ((forestScopes old nodes main true ds).lookup node).getD [] = prior at found extends_
    cases entry : prior.find? (·.key == key) with
    | none => simp [need, entry] at found
    | some value => simpa [need, extends_ key value entry] using (show value = slot by simpa [need, entry] using found)

theorem reserved_lookup_after_params (locals params captures : List Slot) (key : String)
    (valid : ∀ slot ∈ params, plainSlot slot.key = true) (reserved : plainSlot key = false) :
    (locals ++ (params ++ captures)).find? (·.key == key) =
      (locals ++ captures).find? (·.key == key) := by
  have absent : params.find? (·.key == key) = none := by
    apply List.find?_eq_none.mpr
    intro slot member same
    have eq : slot.key = key := eq_of_beq same
    have := valid slot member
    simp_all
  simp [List.find?_append, absent]

private theorem compatibleParams (accepted : compatibleWindow old fresh = true) :
    ScopeExtends (windowSlots old) (windowSlots fresh) := by
  simp only [compatibleWindow, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at accepted
  intro key slot found
  have eq : slot.key = key := eq_of_beq (List.find?_some (p := fun s : Slot => s.key == key) found)
  exact eq ▸ accepted.1.1.2 slot (List.mem_of_find?_eq_some found)

private theorem compatibleRoot (accepted : compatibleWindow old fresh = true)
    (reserved : ∀ slot ∈ captures, plainSlot slot.key = false) :
    ScopeExtends (windowSlots old ++ captures) (windowSlots fresh ++ captures) := by
  intro key slot found
  cases first : (windowSlots old).find? (·.key == key) with
  | some previous => simpa [List.find?_append, compatibleParams accepted key previous first] using
      (show previous = slot by simpa [List.find?_append, first] using found)
  | none =>
    have capture : captures.find? (·.key == key) = some slot := by simpa [List.find?_append, first] using found
    have eq : slot.key = key := eq_of_beq (List.find?_some (p := fun s : Slot => s.key == key) capture)
    have valid : ∀ item ∈ windowSlots fresh, plainSlot item.key = true := by
      simp only [compatibleWindow, Bool.and_eq_true, List.all_eq_true] at accepted
      intro item member
      obtain ⟨prior,inside,rfl⟩ := List.mem_map.mp member
      exact accepted.1.2 prior inside
    simpa using (reserved_lookup_after_params [] _ captures key valid (eq ▸ reserved slot (List.mem_of_find?_eq_some capture))).trans capture

theorem wovenLayer_checked (accepted : compatibleWindow patch.api.params target.params = true)
    (checked : checkLayerBody ds domains patch = .ok ()) :
    checkLayerBody ds domains (patch.wovenLayer target) = .ok () := by
  cases body : patch.body with
  | none => simpa [checkLayerBody, Patch.wovenLayer, body] using checked
  | some tree =>
    cases location : need (domains.lookup patch.id.pkg) "缺少补丁域" with
    | error message => simp [checkLayerBody, body, location, Bind.bind, Except.bind] at checked
    | ok domain =>
      simp only [checkLayerBody, Patch.wovenLayer, body, location, Bind.bind, Except.bind] at checked ⊢
      apply checkForest_extends _ _ _ _ _ checked
      · exact compatibleParams accepted
      · have hostKey (key : String) : plainSlot ("host." ++ key) = false := by
          simp [plainSlot, String.contains_char_eq, String.toList_append]
        apply compatibleRoot accepted
        have resultKey : plainSlot "$result" = false := by
          have starts : "$result".startsWith "$" := String.startsWith_string_iff.mpr ⟨"result".toList, rfl⟩
          simp [plainSlot, starts]
        cases adv : patch.advice <;> simp [Patch.bodyApi, adv, hostKey, List.mem_map] <;> grind
      · simp [Patch.bodyApi, windowSlots]
      · simp [Patch.bodyApi, windowSlots]
      · rfl

theorem wovenLayer_bodyless (bodyless : patch.body = none) :
    checkLayerBody declarations domains (patch.wovenLayer target) = checkLayerBody declarations domains patch := by
  simp [checkLayerBody, Patch.wovenLayer, bodyless]

theorem wovenLayer_bodyApi_same {patch : Patch} {target : Interface}
    (same : target.params.map (fun slot => {slot with defaultRoot := none}) =
      patch.api.params.map (fun slot => {slot with defaultRoot := none})) :
    (patch.wovenLayer target).bodyApi = patch.bodyApi := by
  cases patch.advice <;> simp_all [Patch.wovenLayer, Patch.bodyApi, windowSlots]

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
  | cons slot rest => simp [compatibleWindow, windowSlots] at compatible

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
  exact adjustValue_perm (permuted.filterMap modifier) ty value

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

theorem weaveCode_decl_checked (woven : weaveCode shapes patches active = .ok program)
    (member : decl ∈ program.ds) (enabled : active decl.id = true) :
    checkDeclBody program.ds program.domains decl = .ok () := by
  unfold weaveCode at woven
  cases input : checkWeaveInputs shapes patches active with
  | error message => simp [input, Bind.bind, Except.bind] at woven
  | ok sorted =>
    cases built : weaveRegions shapes.ds sorted active with
    | error message => simp [input, built, Bind.bind, Except.bind] at woven
    | ok regions =>
      simp [input, built, Bind.bind, Except.bind, pure, Except.pure] at woven
      subst program
      apply forM_checked_member (items := shapes.ds.filter (fun d => active d.id)) _ (List.mem_filter.mpr ⟨member,enabled⟩)
      unfold checkWeaveInputs at input
      cases trees : (fallbackTrees shapes.ds).forM (fun (target,tree) => checkFallbackBody shapes target tree) with
      | error message => simp [trees, Bind.bind, Except.bind] at input
      | ok result =>
        cases checked : checkWeaveDecls shapes active with
        | error message => simp [trees, checked, Bind.bind, Except.bind] at input
        | ok done_ => cases done_; exact checked

theorem checkedWeave_decl_checked (accepted : checkedWeave artifacts = .ok program)
    (member : decl ∈ program.ds) : checkDeclBody program.ds program.domains decl = .ok () := by
  have linked := checkedWeave_linked accepted
  unfold link at linked
  cases shaped : linkShapes artifacts with
  | error message => simp [shaped, Bind.bind, Except.bind] at linked
  | ok shapes =>
    rw [shaped] at linked
    exact weaveCode_decl_checked linked member rfl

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

theorem weaveLayers_checked {target : Interface}
    (accepted : checkWeaveInputs shapes patches active = .ok sorted)
    (anchorOK : anchorApi shapes.ds anchor = .ok target)
    (woven : weaveLayers shapes.ds anchor sorted = .ok layers) :
    ∀ layer ∈ layers, checkLayerBody shapes.ds shapes.domains layer = .ok () := by
  rw [weaveLayers_map anchorOK woven]
  intro layer membership
  obtain ⟨patch,member,rfl⟩ := List.mem_map.mp membership
  obtain ⟨source, sameAnchor⟩ := List.mem_filter.mp member
  have targetEq : patch.target = anchor := Anchor.eq_of_beq sameAnchor
  have window := checkPatch_window (targetEq ▸ anchorOK) (checkWeaveInputs_patch_checked accepted source)
  exact wovenLayer_checked window.1 window.2.2.2

theorem weaveLayers_checked_emptyWindow {target : Interface}
    (accepted : checkWeaveInputs shapes patches active = .ok sorted)
    (anchorOK : anchorApi shapes.ds anchor = .ok target) (_empty : target.params = [])
    (woven : weaveLayers shapes.ds anchor sorted = .ok layers) :
    ∀ layer ∈ layers, checkLayerBody shapes.ds shapes.domains layer = .ok () :=
  weaveLayers_checked accepted anchorOK woven

theorem anchorApi_entry (found : lookup declarations owner = .ok decl)
    (entry : (decl.body.isSome || decl.kind == .function || decl.kind == .constant) = true) :
    anchorApi declarations ⟨owner,"$entry"⟩ = .ok {decl.api with captures := decl.api.params} := by
  simp [anchorApi, found, entry, require, Bind.bind, Except.bind, pure, Except.pure]

theorem anchorNodeApi_apply (operation : node.op = .apply plan) (access : node.access = .value)
    (found : resolveTarget declarations plan = .ok callee) :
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

private theorem mapM_origin {items : List α} {build : α → Check β}
    (built : items.mapM build = .ok results) (member : result ∈ results) :
    ∃ item ∈ items, build item = .ok result := by
  induction items generalizing results with
  | nil => cases built; simp at member
  | cons first rest ih =>
    cases headResult : build first with
    | error msg => simp [List.mapM_cons, headResult, Bind.bind, Except.bind] at built
    | ok head =>
      cases tailResult : rest.mapM build with
      | error msg => simp [List.mapM_cons, headResult, tailResult, Bind.bind, Except.bind] at built
      | ok tail =>
        simp [List.mapM_cons, headResult, tailResult, Bind.bind, Except.bind, pure, Except.pure] at built
        subst results
        rcases List.mem_cons.mp member with rfl | inside
        · exact ⟨first,by simp,headResult⟩
        · obtain ⟨item,prior,found⟩ := ih tailResult inside
          exact ⟨item,List.mem_cons_of_mem _ prior,found⟩

private theorem region_layers_built (built : weaveRegions ds sorted active = .ok regions)
    (member : (anchor,region) ∈ regions) : weaveLayers ds anchor sorted = .ok region.layers := by
  unfold weaveRegions at built
  generalize groupsEq : List.mapM (m := Except String)
    (fun decl => do (← regionEntries decl).mapM (weaveRegion ds sorted decl.id))
    (ds.filter (fun decl => active decl.id)) = groups at built
  cases groups with
  | error msg => contradiction
  | ok groups =>
    cases built
    obtain ⟨group,inGroups,inGroup⟩ := List.mem_flatten.mp (List.mem_reverse.mp member)
    obtain ⟨decl,_,groupEq⟩ := mapM_origin groupsEq inGroups
    cases entriesEq : regionEntries decl with
    | error msg => simp [entriesEq, Bind.bind, Except.bind] at groupEq
    | ok entries =>
      simp only [entriesEq, Bind.bind, Except.bind] at groupEq
      obtain ⟨entry,_,entryEq⟩ := mapM_origin groupEq inGroup
      unfold weaveRegion at entryEq
      cases layersEq : weaveLayers ds ⟨decl.id,entry.1⟩ sorted with
      | error msg => simp [layersEq, Bind.bind, Except.bind] at entryEq
      | ok layers =>
        simp [layersEq, Bind.bind, Except.bind, pure, Except.pure] at entryEq
        obtain ⟨rfl,rfl⟩ := entryEq
        exact layersEq

theorem checkedWeave_program_checked (accepted : checkedWeave artifacts = .ok program) :
    (∀ decl ∈ program.ds, checkDeclBody program.ds program.domains decl = .ok ()) ∧
    (∀ anchor region, (anchor,region) ∈ program.regions → ∀ layer ∈ region.layers,
      checkLayerBody program.ds program.domains layer = .ok ()) := by
  refine ⟨fun _ => checkedWeave_decl_checked accepted, ?_⟩
  have linked := checkedWeave_linked accepted
  unfold link at linked
  cases shaped : linkShapes artifacts with
  | error msg => simp [shaped, Bind.bind, Except.bind] at linked
  | ok shapes =>
    rw [shaped] at linked
    change weaveCode shapes _ _ = .ok program at linked
    unfold weaveCode at linked
    generalize input : checkWeaveInputs _ _ _ = sorted at linked
    cases sorted with
    | error msg => contradiction
    | ok sorted =>
      simp only [Bind.bind, Except.bind] at linked
      generalize built : weaveRegions _ _ _ = regions at linked
      cases regions with
      | error msg => contradiction
      | ok regions =>
        cases linked
        intro anchor region inside layer member
        have layers := region_layers_built built inside
        cases target : anchorApi shapes.ds anchor with
        | ok api => exact weaveLayers_checked input target layers layer member
        | error msg =>
          unfold weaveLayers at layers
          obtain ⟨patch,_,found⟩ := mapM_origin layers member
          simp [target, Bind.bind, Except.bind] at found

/-- **织入不破坏检查（一般情形）。**

任意通过 `checkedWeave` 装载的程序，其

* 每个启用的声明体，以及
* 每个区域上的每一层织入补丁体，

都仍然通过声明体与补丁层的检查。这正是"任意通过检查的补丁层，在任意通过检查的
程序上织入，结果仍然通过检查"的程序级形式：`checkedWeave` 就是装载时对全部补丁做
窗口兼容、声明检查、层体检查与区域织入的那一次组合检查；结论说这些检查在织入产物
上逐项成立。

三个特殊情况与它的关系：

* `weaveLayers_checked_noParams`：目标窗口没有参数，此时兼容窗口强制补丁也没有参数，
  层体检查与原来逐字相同；
* `weaveLayers_checked_sameParams`：目标与补丁的参数（去默认根）完全相同，层体检查
  在换名后逐字相同；
* `weaveLayers_checked_emptyWindow`：空窗口是 `weaveLayers_checked` 的直接特例。

一般情形由 `weaveLayers_checked` 承担：它只要求补丁窗口与目标窗口兼容，不要求参数
相同或为空，因此覆盖任意可兼容的补丁层。 -/
theorem weaving_preserves_checking (accepted : checkedWeave artifacts = .ok program) :
    (∀ decl ∈ program.ds, checkDeclBody program.ds program.domains decl = .ok ()) ∧
    (∀ anchor region, (anchor,region) ∈ program.regions → ∀ layer ∈ region.layers,
      checkLayerBody program.ds program.domains layer = .ok ()) ∧
    -- 装载期的实例闭包检查（受约束形参的断言、按实际实例判定 impl 冲突、
    -- 多态递归的有限性）在装载前已经通过，且只依赖制品（`artifacts`），
    -- 因此织入产物同样满足它。规范 85–86 行把这些列为装载错误。
    validateInstances artifacts = .ok () :=
  ⟨(checkedWeave_program_checked accepted).1,
   (checkedWeave_program_checked accepted).2,
   checkedWeave_instances accepted⟩

/-- 织入只在区域表上加层，不改声明表；因此 `verify` 的结果与织入前相同。 -/
theorem weaving_preserves_verify (shaped : linkShapes artifacts = .ok shapes)
    (woven : link artifacts = .ok program) : verify artifacts program = verify artifacts shapes :=
  link_verify_eq shaped woven

/-- 组合检查通过的程序一定能装载：`prepare` 不失败。 -/
theorem weaving_preserves_loading (accepted : checkedWeave artifacts = .ok program) :
    ∃ code, prepare program (artifacts.flatMap Artifact.patches) (fun _ => true) = .ok code :=
  checkedWeave_prepared accepted

end Faux.Core
