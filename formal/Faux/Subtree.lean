import Faux.SequenceEdit

namespace Faux

theorem header_view (pre addr : Path) (old : Val) : header (view pre old) addr = header old (pre ++ addr) := by
  induction old with
  | nil => rfl
  | cons entry rest ih =>
    obtain ⟨path,cell⟩ := entry
    cases h : strip pre path with
    | none => have ne : pre ++ addr ≠ path := fun eq => strip_none.mp h ⟨addr,eq⟩
              simpa [view,h,header,getSlot,ne] using ih
    | some suffix => have eq := strip_some.mp h; subst path
                     by_cases same : addr = suffix <;> simp_all [view,header,getSlot]

theorem header_graft_inside (pre addr : Path) (old new : Val) : header (graft pre old new) (pre ++ addr) = header new addr := by
  induction old with
  | nil => induction new with
    | nil => rfl
    | cons entry rest ih => obtain ⟨path,cell⟩ := entry; by_cases eq : addr = path <;> simp_all [graft,under,header,getSlot]
  | cons entry rest ih => obtain ⟨path,cell⟩ := entry
                          cases h : strip pre path with
                          | none => have ne : pre ++ addr ≠ path := fun eq => strip_none.mp h ⟨_,eq⟩
                                    simpa [graft,h,header,getSlot,ne] using ih
                          | some suffix => simpa [graft,h] using ih

def Rebuild (before : Val) (ty : Ty) (part : Step) (child : Ty) :=
  ∀ tail, (header before (part :: tail)).isSome → HasType (view [part] before) child ∧
    ∀ new, HasType new child → HasType (graft [part] before new) ty

private def branches (label : α → Step) (xs : List (α × Val)) := xs.flatMap fun (key,val) => under [label key] val

private theorem unique_value {xs : List (α × β)} (distinct : (xs.map Prod.fst).Nodup)
    (left : (key,a) ∈ xs) (right : (key,b) ∈ xs) : a = b := by
  induction xs with
  | nil => contradiction
  | cons head rest ih => obtain ⟨k,v⟩ := head; simp_all; grind

private theorem branch_lookup {xs : List (α × Val)} {label : α → Step} (inj : ∀ x y, label x = label y → x = y)
    (distinct : (xs.map Prod.fst).Nodup) (member : (key,val) ∈ xs) (tail : Path) :
    header (branches label xs) (label key :: tail) = header val tail := by
  induction xs with
  | nil => contradiction
  | cons head rest ih =>
    obtain ⟨k,v⟩ := head; simp only [List.map_cons,List.nodup_cons] at distinct
    change header (under [label k] v ++ branches label rest) _ = _
    rw [lookup_append,lookup_under]
    rcases List.mem_cons.mp member with eq | mem
    · cases eq
      have absent : header (branches label rest) (label key :: tail) = none := by
        have notMem := distinct.1; clear ih distinct member
        induction rest with
        | nil => rfl
        | cons entry more ih => obtain ⟨k',v'⟩ := entry
                                simp only [List.map_cons,List.mem_cons,not_or] at notMem
                                change header (under [label k'] v' ++ branches label more) _ = _
                                simp [lookup_append,lookup_under,show label key ≠ label k' from fun eq => notMem.1 (inj _ _ eq),ih notMem.2]
      simp [absent]
    · have ne : label key ≠ label k := fun eq => distinct.1 (inj _ _ eq ▸ List.mem_map_of_mem mem (f := Prod.fst))
      simpa [ne] using ih distinct.2 mem

private theorem branch_absent {label : α → Step} (xs : List (α × Val)) (no : ∀ x ∈ xs, label x.1 ≠ part) :
    header (branches label xs) (part :: tail) = none := by
  induction xs with
  | nil => rfl
  | cons entry rest ih => obtain ⟨key,val⟩ := entry
                          change header (under [label key] val ++ branches label rest) _ = _
                          simp [lookup_append,lookup_under,show part ≠ label key from Ne.symm (no _ (.head _)),ih (fun x mem => no x (.tail _ mem))]

private def updatedItems [DecidableEq α] (key : α) (new : Val) (xs : List (α × Val)) :=
  xs.map fun (k,v) => (k,if k = key then new else v)

private theorem updated_keys [DecidableEq α] (xs : List (α × Val)) (key : α) (new : Val) :
    (updatedItems key new xs).map Prod.fst = xs.map Prod.fst := by simp [updatedItems,List.map_map,Function.comp_def]

private theorem update_equiv [DecidableEq α] {cell : Cell} {label : α → Step}
    (inj : ∀ x y, label x = label y → x = y) {xs : List (α × Val)}
    (distinct : (xs.map Prod.fst).Nodup) (found : (key,val) ∈ xs) (new : Val) :
    SameValue (([],cell) :: branches label (updatedItems key new xs))
      (graft [label key] (([],cell) :: branches label xs) new) := by
  intro addr
  cases addr with
  | nil => rw [header_frame (by simp)]; rfl
  | cons part tail =>
    by_cases eq : part = label key
    · subst part
      rw [show label key :: tail = [label key] ++ tail from rfl,header_graft_inside]
      apply branch_lookup inj (by rwa [updated_keys])
      simp [updatedItems]; exact ⟨_,_,found,rfl,by simp⟩
    · rw [header_frame (by simpa using Ne.symm eq)]
      change header (branches label (updatedItems key new xs)) _ = header (branches label xs) _
      clear found distinct
      induction xs with
      | nil => rfl
      | cons entry rest ih => obtain ⟨k,v⟩ := entry
                              change header (under [label k] (if k = key then new else v) ++ branches label (updatedItems key new rest)) _ = header (under [label k] v ++ branches label rest) _
                              rw [lookup_append,lookup_append,lookup_under,lookup_under,ih]
                              by_cases same : k = key <;> simp_all

private theorem graft_equiv (same : SameValue left right) (pre : Path) (new : Val) :
    SameValue (graft pre left new) (graft pre right new) := by
  intro addr; by_cases inside : pre <+: addr
  · obtain ⟨tail,rfl⟩ := inside; simp [header_graft_inside]
  · simpa [header_frame inside] using same addr

private theorem assoc_rebuild [DecidableEq α] {label : α → Step} {xs : List (α × Val)} {cell : Cell}
    (inj : ∀ x y, label x = label y → x = y) (distinct : (xs.map Prod.fst).Nodup)
    (typed : ∀ val, (key,val) ∈ xs → HasType val child)
    (build : ∀ new, HasType new child → HasType (([],cell) :: branches label (updatedItems key new xs)) ty) :
    Rebuild (([],cell) :: branches label xs) ty (label key) child := by
  intro tail live
  obtain ⟨val,found⟩ : ∃ val, (key,val) ∈ xs := by
    apply Classical.byContradiction; intro no
    have missing := branch_absent (label := label) (tail := tail) xs (part := label key) (by
      rintro ⟨k,v⟩ mem eq; have equal : k = key := inj _ _ eq; subst k; exact no ⟨_,mem⟩)
    change (header (branches label xs) _).isSome = true at live; simp [missing] at live
  refine ⟨.equivalent (typed _ found) (fun path => ?_),fun new ht => .equivalent (build new ht) (update_equiv inj distinct found _)⟩
  rw [header_view]; exact (branch_lookup inj distinct found _).symm

private theorem variant_graft (tag : String) (original new : Val) : SameValue (variant tag new)
    (graft [.arm tag] (variant tag original) new) := by
  intro addr; cases addr with
  | nil => rw [header_frame (by simp)]; rfl
  | cons part tail => by_cases eq : part = .arm tag
                      · subst part; rw [show Step.arm tag :: tail = [Step.arm tag] ++ tail from rfl,header_graft_inside]
                        change header (under [_] new) _ = _; simp [lookup_under]
                      · rw [header_frame (by simpa using Ne.symm eq)]; change header (under [_] new) _ = header (under [_] _) _; simp [lookup_under,eq]

theorem component_rebuild (typed : HasType old ty) (component : Component ty part child) : Rebuild old ty part child := by
  induction typed with
  | basic => cases component
  | product distinct names typed =>
    cases component with | field member =>
      apply assoc_rebuild (label := Step.field) (fun _ _ eq => Step.field.inj eq) (names ▸ distinct)
        (fun val mem => typed _ val _ mem member)
      intro new ht; apply HasType.product distinct ((updated_keys ..).trans names)
      intro k v t mem field; simp only [updatedItems,List.mem_map] at mem
      obtain ⟨⟨key,original⟩,found,eq⟩ := mem; cases eq
      split <;> first | exact typed _ _ _ found field | skip
      rename_i same; dsimp at same field; subst key; cases unique_value distinct member field; exact ht
  | family distinct typed =>
    cases component; apply assoc_rebuild (label := Step.key) (fun _ _ eq => Step.key.inj eq) distinct (fun _ mem => typed _ mem)
    intro new ht; apply HasType.family (by rwa [updated_keys]); intro item mem
    obtain ⟨⟨k,v⟩,found,rfl⟩ := List.mem_map.mp mem; dsimp; split <;> first | exact ht | exact typed _ found
  | arm distinct member payload =>
    cases component with | @arm tag _ _ selected =>
      intro tail live
      change (header (under [_] _) _).isSome = true at live
      rw [lookup_under] at live; dsimp at live; split at live <;> simp_all only [Step.arm.injEq,Option.isSome_none,Bool.false_eq_true]
      rename_i eq; subst_vars
      cases unique_value distinct member selected
      refine ⟨.equivalent payload (fun path => ?_), fun new ht => .equivalent (.arm distinct member ht) (variant_graft _ _ _)⟩
      rw [header_view]; change _ = header (under [_] _) (_ :: path); simp [lookup_under]
  | @sequence items ty typed =>
    cases component with | @index _ idx =>
      intro tail live; rw [sequence_header] at live
      cases found : items[idx]? with
      | none => simp [found] at live
      | some val =>
        have bound : idx < items.length := by grind
        refine ⟨.equivalent (typed _ (List.mem_of_getElem? found)) (fun path => ?_),fun new ht => .equivalent (val := sequence (items.set idx new)) (.sequence (by
          intro v mem; rcases List.mem_or_eq_of_mem_set mem with old | rfl; exact typed _ old; exact ht)) (fun addr => ?_)⟩
        · simp [header_view,sequence_header,found]
        · cases addr with
          | nil => rw [header_frame (by simp)]; simp [sequence_header]
          | cons part rest => by_cases eq : part = .idx idx
                              · subst part; rw [show Step.idx idx :: rest = [Step.idx idx] ++ rest from rfl,header_graft_inside]; simp [sequence_header,bound]
                              · rw [header_frame (by simpa using Ne.symm eq)]; cases part <;> simp_all [sequence_header,List.getElem?_set]; grind
  | equivalent typed same ih =>
    intro tail live; obtain ⟨childOK,build⟩ := ih component tail (by rwa [same])
    exact ⟨.equivalent childOK (fun path => by simpa only [header_view] using same ([part] ++ path)),fun new ht => .equivalent (build new ht) (graft_equiv same _ _)⟩

private theorem nested_graft (part : Step) (rest : Path) (old new : Val) : SameValue
    (graft [part] old (graft rest (view [part] old) new)) (graft (part :: rest) old new) := by
  intro addr; by_cases outer : [part] <+: addr
  · obtain ⟨tail,rfl⟩ := outer; rw [header_graft_inside]
    by_cases inner : rest <+: tail
    · obtain ⟨suffix,rfl⟩ := inner; exact (header_graft_inside rest suffix _ _).trans (header_graft_inside (part :: rest) suffix _ _).symm
    · rw [header_frame inner,header_frame (by simpa using inner),header_view]
  · rw [header_frame outer,header_frame (fun inside => outer (List.IsPrefix.trans (by simp) inside))]

theorem path_rebuild (typed : HasType old ty) (path : PathType ty addr child)
    (live : (header old addr).isSome) : HasType (view addr old) child ∧
    ∀ new, HasType new child → HasType (graft addr old new) ty := by
  induction path generalizing old with
  | root => exact ⟨.equivalent typed (fun path => by simp [header_view]),fun new ht => by simpa [graft_root] using ht⟩
  | @down ty part mid rest child comp _ ih =>
    obtain ⟨sub,build⟩ := component_rebuild typed comp rest live
    obtain ⟨viewOK,inner⟩ := ih sub (by simpa [header_view] using live)
    exact ⟨.equivalent viewOK (fun path => by simp [header_view]),fun new ht => .equivalent (build _ (inner new ht)) (nested_graft _ _ _ _)⟩

private theorem seq_rep (ht : HasType old (.sequence ty)) : ∃ items, SameValue old (sequence items) ∧ ∀ v ∈ items, HasType v ty := by
  generalize eq : Ty.sequence ty = target at ht
  induction ht <;> cases eq
  case sequence => exact ⟨_,fun _ => rfl,by assumption⟩
  case equivalent => rename_i ih; obtain ⟨items,rep,members⟩ := ih rfl; refine ⟨items,fun addr => Eq.trans (Eq.symm ?_) (rep addr),members⟩; apply_assumption

private theorem family_rep (ht : HasType old (.family ty)) : ∃ items, SameValue old (family items) ∧
    (items.map Prod.fst).Nodup ∧ ∀ item ∈ items, HasType item.2 ty := by
  generalize eq : Ty.family ty = target at ht
  induction ht <;> cases eq
  case family => exact ⟨_,fun _ => rfl,by assumption,by assumption⟩
  case equivalent => rename_i ih; obtain ⟨items,rep,members⟩ := ih rfl; refine ⟨items,fun addr => Eq.trans (Eq.symm ?_) (rep addr),members⟩; apply_assumption

private theorem root_live (ht : HasType old ty) : (header old []).isSome := by
  induction ht <;> first | rfl | (rename_i same ih; rw [← same]; exact ih)

private theorem key_insert_type (ht : HasType old (.family ty)) (missing : header old [.key key] = none)
    (newOK : HasType new ty) : HasType (graft [.key key] old new) (.family ty) := by
  obtain ⟨items,rep,distinct,members⟩ := family_rep ht
  have fresh : key ∉ items.map Prod.fst := by
    intro mem; obtain ⟨⟨k,v⟩,found,rfl⟩ := List.mem_map.mp mem
    rw [rep] at missing
    change header (branches Step.key items) (.key k :: []) = none at missing
    rw [branch_lookup (fun _ _ eq => Step.key.inj eq) distinct found] at missing
    have live := root_live (members _ found); simp [missing] at live
  refine .equivalent (val := family ((key,new) :: items)) (.family (by simpa using And.intro fresh distinct) (by intro item mem; rcases mem with _ | ⟨_,mem⟩; exact newOK; exact members _ mem)) ?_
  intro addr; cases addr with
  | nil => rw [header_frame (by simp),rep]; rfl
  | cons part tail => by_cases eq : part = .key key
                      · subst part; exact (branch_lookup (label := Step.key) (fun _ _ h => Step.key.inj h) (xs := (key,new) :: items) (by simpa using And.intro fresh distinct) (.head _) tail).trans (header_graft_inside [Step.key key] tail _ _).symm
                      · rw [header_frame (by simpa using Ne.symm eq),rep]; change header (under [_] new ++ branches Step.key items) _ = _; simp [lookup_append,lookup_under,eq]; rfl

private theorem key_erase_type (ht : HasType old (.family ty)) (key : Nat) : HasType (graft [.key key] old []) (.family ty) := by
  obtain ⟨items,rep,distinct,members⟩ := family_rep ht
  let kept := items.filter (fun item => item.1 != key)
  have sub : List.Sublist kept items := List.filter_sublist
  refine .equivalent (val := family kept) (.family ((sub.map Prod.fst).nodup distinct) (fun i mem => members i (sub.subset mem))) ?_
  intro addr; cases addr with
  | nil => rw [header_frame (by simp),rep]; rfl
  | cons part tail => by_cases eq : part = .key key
                      · subst part; apply Eq.trans _ (header_graft_inside [Step.key key] tail old []).symm
                        exact branch_absent kept (fun x mem eq => by have ne := (List.mem_filter.mp mem).2; simp_all)
                      · rw [header_frame (by simpa using Ne.symm eq),rep]; change header (branches Step.key kept) _ = header (branches Step.key items) _
                        dsimp [kept]; clear sub distinct members rep
                        induction items with
                        | nil => rfl
                        | cons entry rest ih => obtain ⟨k,v⟩ := entry
                                                by_cases same : k = key <;> simp_all [branches,lookup_append,lookup_under]

theorem path_snoc (path : PathType ty addr mid) (part : Component mid step child) : PathType ty (addr ++ [step]) child := by
  induction path with
  | root => exact .down part .root
  | down c _ ih => exact .down c (ih part)

private theorem guard_eq {p : Prop} [Decidable p] (result : Patch) :
    (guard p : Option Unit).bind (fun _ => some result) = some out ↔ p ∧ result = out := by by_cases h : p <;> simp [guard,h,failure]

private theorem seq_item_live (rep : SameValue (view addr old) (sequence items))
    (members : ∀ v ∈ items, HasType v ty) (bound : idx < items.length) : (header old (addr ++ [.idx idx])).isSome := by
  have look := rep [.idx idx]; simp [header_view,sequence_header,List.getElem?_eq_getElem bound] at look
  rw [look]; exact root_live (members _ (List.getElem_mem ..))

theorem transition_typed (ht : HasType old ty) (legal : LegalEdit ty edit) : HasType (transition old edit).value ty := by
  obtain ⟨addr,action⟩ := edit
  obtain ⟨child,path,legal⟩ := legal
  cases compiled : compileEdit ⟨addr,action⟩ old with
  | none => simpa [transition,compiled] using ht
  | some patch =>
    simp only [transition,compiled,Patch.finish]
    cases cell : header old addr <;> simp only [compileEdit,cell] at compiled
    case none => contradiction
    rename_i head
    obtain ⟨target,rebuild⟩ := path_rebuild ht path (by simp [cell])
    cases legal <;> cases head <;> simp [guard_eq] at compiled <;>
      (first | subst patch | obtain ⟨bound,rfl⟩ := compiled) <;>
      first | apply rebuild; assumption | exact rebuild _ (.sequence (by assumption)) | exact rebuild _ (.family (by assumption) (by assumption)) | exact rebuild _ (.arm (by assumption) (by assumption) (by assumption)) | skip
    all_goals first
      | apply (path_rebuild ht (path_snoc path .key) (by assumption)).2; assumption
      | obtain ⟨items,rep,members⟩ := seq_rep target
        have len := rep []; simp [header_view,cell,sequence_header] at len; subst_vars
        first
          | exact (path_rebuild ht (path_snoc path .index) (seq_item_live rep members bound)).2 _ (by assumption)
          | apply rebuild; apply HasType.equivalent (.sequence ?_) (fun a => (resize_append_list rep _ a).symm); simp_all; grind
          | apply rebuild; apply HasType.equivalent (.sequence ?_) (fun a => (resize_insert_list rep (by assumption) _ a).symm); intro v mem; rcases (List.mem_insertIdx (by assumption)).mp mem with rfl | found <;> solve | assumption | exact members _ found
          | apply rebuild; apply HasType.equivalent (.sequence ?_) (fun a => (resize_erase_list rep (by assumption) a).symm); exact fun _ mem => members _ (List.mem_of_mem_eraseIdx mem)
      | apply rebuild; apply key_insert_type target _ (by assumption); simpa [header_view] using bound
      | exact rebuild _ (key_erase_type target _)

end Faux
