import Faux.Weave

namespace Faux.B.W

abbrev Flow := Delta → Delta → Prop
abbrev Carries (src dst : List SortB) (ren : Nat → Nat) :=
  ∀ i sort, src[i]? = some sort → dst[ren i]? = some sort
abbrev Injects (ren : Nat → Nat) := ∀ i j, ren i = ren j → i = j
abbrev CodeWT (api : Interface) (ctx : List SortB) (row : Row) (sort : SortB) (flow : Flow) (c : Code) :=
  ∀ ren dst, Injects ren → Carries ctx dst ren → ∀ pre post, flow pre post → Checks api dst row (c ren) sort pre post

inductive Local (ctx : List SortB) (self : Row) (need : Flow) : Nat → Body → Delta → Delta → Prop where
  | next : need pre post → Local ctx self need d .next pre post
  | num : Local ctx self need d (.num n) delta delta
  | var : i < d → Local ctx self need d (.localVar i) delta delta
  | load : ctx[i]? = some (.place .basic) → Effect.read ∈ self → Local ctx self need d (.load i) delta delta
  | store : ctx[i]? = some (.place .basic) → Effect.write ∈ self → Local ctx self need d v pre post →
      Local ctx self need d (.store i v) pre post
  | plus : Local ctx self need d a pre mid → Local ctx self need d b mid post → Local ctx self need d (.plus a b) pre post
  | emit : Effect.emit ∈ self → Local ctx self need d v pre post → Local ctx self need d (.emit v) pre post
  | bind : Local ctx self need d a pre mid → Local ctx self need (d+1) b mid post → Local ctx self need d (.bind a b) pre post
  | cond : Local ctx self need d a pre mid → Local ctx self need d b mid post → Local ctx self need d c mid post →
      Local ctx self need d (.cond a b c) pre post

private abbrev NumSort := SortB.data .basic
private def locals (depth : Nat) := List.replicate depth NumSort

theorem lower_local (typed : Local ctx self need depth body pre post)
    (inc : ∀ eff ∈ self, eff ∈ row) (env : Carries ctx dst ren)
    (downOK : ∀ d x y, need x y → Checks api (locals d ++ dst) row (down d) NumSort x y) :
    Checks api (locals depth ++ dst) row (body.lower ren down depth) NumSort pre post := by
  have lookup : ∀ d i sort, ctx[i]? = some sort → (locals d ++ dst)[d + ren i]? = some sort := by
    intro d i sort h; simpa [locals, List.getElem?_append_right] using env i sort h
  induction typed with
  | next need => exact downOK _ _ _ need
  | num => exact .lit (.basic _)
  | var h => apply Checks.var; simp [locals, List.getElem?_append_left, h]
  | load slot eff => exact .call (.fn .read) (.cons (.var (lookup _ _ _ slot)) .forward .nil rfl) (by simpa using inc _ eff)
  | store slot eff _ ih => exact .call (.fn .write) (.cons (.var (lookup _ _ _ slot)) .forward (.cons ih .value .nil rfl) rfl) (by simpa using inc _ eff)
  | plus _ _ left right => exact .call (.fn .plus) (.cons left .value (.cons right .value .nil rfl) rfl) (by simp)
  | emit eff _ ih => exact .call (.fn .emit) (.cons ih .value .nil rfl) (by simpa using inc _ eff)
  | bind _ _ left right => exact .bind left (by simpa [locals, List.replicate_succ] using right)
  | cond _ _ _ test yes no => exact .cond test yes no

structure Contract (ctx : List SortB) (row : Row) (need offer : Flow) (patch : Patch) : Prop where
  checked : (∀ eff ∈ patch.self, eff ∈ row) ∧ ∀ x y, offer x y → Local ctx patch.self need 0 patch.around x y

inductive ChainWT (ctx : List SortB) (row : Row) : List Patch → Flow → Flow → Prop where
  | nil : ChainWT ctx row [] need need
  | cons : Contract ctx row mid offer patch → ChainWT ctx row ps need mid → ChainWT ctx row (patch :: ps) need offer

theorem chain_preserves (typed : ChainWT ctx row ps need offer) (source : CodeWT api ctx row NumSort need down) :
    CodeWT api ctx row NumSort offer (chain ps down) := by
  induction typed with
  | nil => exact source
  | cons contract _ ih =>
    obtain ⟨inc,body⟩ := contract.checked
    intro ren dst inj env pre post permission
    apply lower_local (body _ _ permission) inc env
    intro d x y h; apply ih source _ _ (fun i j eq => inj i j (Nat.add_left_cancel eq)) _ _ _ h
    intro i sort found; simpa [locals, shifted, List.getElem?_append_right] using env i sort found

theorem under_injects (inj : Injects ren) : Injects (underBinder ren) := by
  intro i j; cases i <;> cases j <;> simp [underBinder]; apply inj

theorem under_carries (env : Carries ctx dst ren) : Carries (s :: ctx) (s :: dst) (underBinder ren) := by
  intro i sort; cases i <;> simp [underBinder]; apply env

private def baseRen (ren : Nat → Nat) : Nat → Nat := underBinder ren
theorem bare_ren (ren : Nat → Nat) (t : Term) : bareBase (rename ren t) = (bareBase t).map (baseRen ren) := by
  cases t <;> rfl
theorem place_ren (ren : Nat → Nat) (t : Term) : placeBase (rename ren t) = (placeBase t).map (baseRen ren) := by
  cases t <;> try rfl
  case call f args =>
    cases f <;> try rfl
    case fn prim =>
      cases prim <;> try rfl
      case project =>
        cases args with
        | nil => rfl
        | cons arg rest => cases rest with
          | nil => exact place_ren ren arg
          | cons => rfl
termination_by sizeOf t

theorem overlap_ren (inj : Injects ren) (a b : Term) : knownOverlap (rename ren a) (rename ren b) = knownOverlap a b := by
  have eq : ∀ x y, (baseRen ren x == baseRen ren y) = (x == y) := by
    intro x y; by_cases h : x = y
    · simp [h]
    · have ne : baseRen ren x ≠ baseRen ren y := fun e => h (under_injects inj _ _ e)
      rw [beq_eq_false_iff_ne.mpr ne,beq_eq_false_iff_ne.mpr h]
  unfold knownOverlap; rw [bare_ren,bare_ren,place_ren,place_ren]
  cases bareBase a <;> cases bareBase b <;> cases placeBase a <;> cases placeBase b <;> simp [eq]

theorem bareClash_ren (inj : Injects ren) (arg : Term) (param : Param) (args : List Term) (params : List Param) :
    bareClash (rename ren arg) param (renameArgs ren args) params = bareClash arg param args params := by
  cases param <;> try rfl
  induction args generalizing params with
  | nil => rfl
  | cons a args ih => cases params with
    | nil => rfl
    | cons p ps =>
      have tail := ih ps; unfold bareClash at tail
      cases p <;> simp [bareClash,renameArgs,overlap_ren inj,tail]

theorem components_ren (ren : Nat → Nat) (t : Term) : components (rename ren t) = components t := by
  cases t <;> try rfl
  case call f args =>
    cases f <;> try rfl
    case fn prim =>
      cases prim <;> try rfl
      case project =>
        cases args with
        | nil => rfl
        | cons arg rest => cases rest with
          | nil => exact congrArg (· ++ _) (components_ren ren arg)
          | cons => rfl
termination_by sizeOf t

theorem adjacent_ren (inj : Injects ren) (a b : Term) : adjacentClash (rename ren a) (rename ren b) = adjacentClash a b := by
  simp only [adjacentClash,place_ren,components_ren]
  cases placeBase a <;> cases placeBase b <;> try rfl
  rename_i x y; by_cases same : x = y
  · simp [same]
  · have ne : baseRen ren x ≠ baseRen ren y := fun e => same (under_injects inj _ _ e)
    simp [beq_eq_false_iff_ne.mpr (Ne.symm ne),beq_eq_false_iff_ne.mpr (Ne.symm same)]

theorem clash_ren (inj : Injects ren) (arg : Term) (param : Param) (args : List Term) (params : List Param) :
    headClash (rename ren arg) param (renameArgs ren args) params = headClash arg param args params := by
  simp only [headClash,bareClash_ren inj]; congr 1
  cases param <;> cases args <;> cases params <;> try rfl
  rename_i p _; cases p <;> first | rfl | exact adjacent_ren inj ..

mutual
theorem checks_rename (h : Checks api ctx row t sort pre post) (inj : Injects ren) (env : Carries ctx dst ren) :
    Checks api dst row (rename ren t) sort pre post := by
  cases h with
  | lit ht => exact .lit ht | name => exact .name _ | var found => exact .var (env _ _ found)
  | fn sig => exact .fn sig | root => exact .root | yieldTask eff => exact .yieldTask eff
  | project cmp eff arg => exact .project cmp eff (checks_rename arg inj env)
  | bind lhs rhs => exact .bind (checks_rename lhs inj env) (checks_rename rhs (under_injects inj) (under_carries env))
  | cond t y n => exact .cond (checks_rename t inj env) (checks_rename y inj env) (checks_rename n inj env)
  | call f args eff => exact .call (checks_rename f inj env) (args_rename args inj env) eff
  | handle mem op body clause =>
    exact .handle mem op (checks_rename body inj env) (fun d => checks_rename (clause d) (under_injects inj) (under_carries env))
termination_by sizeOf t
theorem args_rename (h : ChecksArgs api ctx row ts params pre post) (inj : Injects ren) (env : Carries ctx dst ren) :
    ChecksArgs api dst row (renameArgs ren ts) params pre post := by
  cases h with
  | nil => exact .nil
  | cons arg pass tail ok => exact .cons (checks_rename arg inj env) pass (args_rename tail inj env) (by rwa [clash_ren inj])
termination_by sizeOf ts
end

inductive LocalData (ctx : List SortB) (self : Row) (need : Flow) (result : Ty) :
    List SortB → Body → Ty → Delta → Delta → Prop where
  | next : need x y → LocalData ctx self need result boundCtx .next result x y
  | yieldTask : .suspend ∈ self → LocalData ctx self need result boundCtx .yieldTask .basic x x
  | num : LocalData ctx self need result boundCtx (.num n) .basic x x
  | var {boundCtx : List SortB} : boundCtx[i]? = some (.data ty) → LocalData ctx self need result boundCtx (.localVar i) ty x x
  | load : ctx[i]? = some (.place ty) → .read ∈ self → LocalData ctx self need result boundCtx (.load i) ty x x
  | store : ctx[i]? = some (.place ty) → .write ∈ self → LocalData ctx self need result boundCtx v ty x y →
      LocalData ctx self need result boundCtx (.store i v) .basic x y
  | plus : LocalData ctx self need result boundCtx a .basic x y → LocalData ctx self need result boundCtx b .basic y z →
      LocalData ctx self need result boundCtx (.plus a b) .basic x z
  | emit : .emit ∈ self → LocalData ctx self need result boundCtx v .basic x y → LocalData ctx self need result boundCtx (.emit v) .basic x y
  | bind : LocalData ctx self need result boundCtx a lhs x y → LocalData ctx self need result (.data lhs :: boundCtx) b rhs y z →
      LocalData ctx self need result boundCtx (.bind a b) rhs x z
  | cond : LocalData ctx self need result boundCtx t .basic x y → LocalData ctx self need result boundCtx a ty y z →
      LocalData ctx self need result boundCtx b ty y z → LocalData ctx self need result boundCtx (.cond t a b) ty x z

theorem lower_data (typed : LocalData ctx self need result boundCtx body ty x y) (inc : ∀ e ∈ self, e ∈ row)
    (env : Carries ctx dst ren) (downOK : ∀ (ls : List SortB) x y, need x y →
      Checks api (ls ++ dst) row (down ls.length) (.data result) x y) :
    Checks api (boundCtx ++ dst) row (body.lower ren down boundCtx.length) (.data ty) x y := by
  have lookup (ls : List SortB) := fun i s (h : ctx[i]? = some s) =>
    show (ls ++ dst)[ls.length + ren i]? = some s by simpa [List.getElem?_append_right] using env i s h
  induction typed with
  | next ok => exact downOK _ _ _ ok
  | yieldTask eff => exact .yieldTask (inc _ eff)
  | num => exact .lit (.basic _)
  | var h => exact .var (by rw [List.getElem?_append_left]; exact h; exact (List.getElem?_eq_some_iff.mp h).choose)
  | load slot eff => exact .call (.fn .read) (.cons (.var (lookup _ _ _ slot)) .forward .nil rfl) (by simpa using inc _ eff)
  | store slot eff _ ih => exact .call (.fn .write) (.cons (.var (lookup _ _ _ slot)) .forward (.cons ih .value .nil rfl) rfl) (by simpa using inc _ eff)
  | plus _ _ left right => exact .call (.fn .plus) (.cons left .value (.cons right .value .nil rfl) rfl) (by simp)
  | emit eff _ ih => exact .call (.fn .emit) (.cons ih .value .nil rfl) (by simpa using inc _ eff)
  | bind _ _ left right => exact .bind left right
  | cond _ _ _ test yes no => exact .cond test yes no

inductive DataChain (ctx : List SortB) (row : Row) (ty : Ty) : List Patch → Flow → Flow → Prop where
  | nil : DataChain ctx row ty [] need need
  | cons : (∀ e ∈ patch.self, e ∈ row) → (∀ x y, offer x y → LocalData ctx patch.self mid ty [] patch.around ty x y) →
      DataChain ctx row ty ps need mid → DataChain ctx row ty (patch :: ps) need offer

theorem data_chain_preserves (typed : DataChain ctx row ty ps need offer) (source : CodeWT api ctx row (.data ty) need down) :
    CodeWT api ctx row (.data ty) offer (chain ps down) := by
  induction typed with
  | nil => exact source
  | cons inc localOK _ ih =>
    intro ren dst inj env x y ok
    apply lower_data (localOK _ _ ok) inc env
    intro ls a b h; apply ih source _ _ (fun i j eq => inj i j (Nat.add_left_cancel eq)) _ _ _ h
    intro i sort found; simpa [shifted,List.getElem?_append_right] using env i sort found

theorem after_data {need : Flow} {self : Row} (emitOK : .emit ∈ self) (pass : need x y) :
    LocalData ctx self need ty [] (after event) ty x y :=
  .bind (.next pass) (.bind (.emit emitOK .num) (.var rfl))

inductive HostWT (api : Interface) (ps : List Patch) (row : Row) : List SortB → Host → SortB → Flow → Prop where
  | raw : (∀ x y, flow x y → Checks api ctx row t sort x y) → HostWT api ps row ctx (.raw t) sort flow
  | node : HostWT api ps row ctx body NumSort need → ChainWT ctx row (ps.filter (·.target == site)) need offer →
      HostWT api ps row ctx (.node site body slots) NumSort offer
  | dataNode : HostWT api ps row ctx body (.data ty) need → DataChain ctx row ty (ps.filter (·.target == site)) need offer →
      HostWT api ps row ctx (.node site body slots) (.data ty) offer
  | bind : HostWT api ps row ctx a s left → HostWT api ps row (s :: ctx) b t right →
      HostWT api ps row ctx (.bind a b) t (fun x z => ∃ y, left x y ∧ right y z)
  | cond : HostWT api ps row ctx a NumSort test → HostWT api ps row ctx b t yes → HostWT api ps row ctx c t no →
      HostWT api ps row ctx (.cond a b c) t (fun x z => ∃ y, test x y ∧ yes y z ∧ no y z)

theorem host_preserves (typed : HostWT api ps row ctx host sort flow) : CodeWT api ctx row sort flow (host.lower ps) := by
  induction typed with
  | raw ok => exact fun _ _ inj env x y h => checks_rename (ok x y h) inj env
  | node _ layers ih => exact chain_preserves layers ih
  | dataNode _ layers ih => exact data_chain_preserves layers ih
  | bind _ _ lhs rhs =>
    intro ren dst inj env x z ⟨y,h,k⟩
    exact .bind (lhs _ _ inj env _ _ h) (rhs _ _ (under_injects inj) (under_carries env) _ _ k)
  | cond _ _ _ test yes no =>
    intro ren dst inj env x z ⟨y,h,k,l⟩; exact .cond (test _ _ inj env _ _ h) (yes _ _ inj env _ _ k) (no _ _ inj env _ _ l)

def ClosedDecl (api : Interface) (ps : List Patch) (decl : SourceDecl) (sig : Signature) :=
  decl.modes = sig.params.map Param.mode ∧ ∃ flow post,
    HostWT api ps sig.effects (sig.params.map Param.sort) decl.body (.data sig.result) flow ∧
    flow (sentNames sig.params).reverse post

theorem splice_preserves (closed : Aligned (ClosedDecl api ps) s api.functions) : ProgramWT api (splice s ps) := by
  generalize eq : api.functions = sigs at closed ⊢
  unfold ProgramWT; rw [eq]; clear eq
  induction closed with
  | nil => exact .nil
  | cons decl _ ih =>
    obtain ⟨modes,flow,post,typed,ok⟩ := decl
    exact .cons ⟨modes,post,host_preserves typed id _ (fun _ _ h => h) (fun _ _ h => h) _ _ ok⟩ ih

theorem bound_identity {ps : List Patch} (h : ps.mapM (fun p => bindSite s p policy) = .ok qs) : qs = ps := by
  induction ps generalizing qs with
  | nil => cases h; rfl
  | cons p ps ih =>
    simp only [List.mapM_cons] at h
    cases e : bindSite s p policy with
    | error err => simp [e,bind,Except.bind] at h
    | ok q =>
      have same : q = p := by
        unfold bindSite at e
        split at e <;> (repeat' split at e) <;> cases e; rfl
      cases f : ps.mapM (fun p => bindSite s p policy) with
      | error err => simp [e,f,bind,Except.bind] at h
      | ok tail => simp [e,f,bind,Except.bind,pure,Except.pure] at h; rw [← h,same,ih f]

theorem successful_splice (success : weave s ps policy = .ok program) :
    (ps.map Patch.priority).Nodup ∧ program = splice s (ordered ps) := by
  unfold weave at success
  cases h : ps.mapM (fun p => bindSite s p policy) with
  | error err => simp [h,bind,Except.bind] at success
  | ok bound =>
    subst_vars
    simp [h,bind,Except.bind] at success
    split at success <;> cases success
    have same := bound_identity h; subst bound; exact ⟨(ranks_nodup _).mp (by simpa using (by assumption : ¬ distinctRanks ps = false)),rfl⟩

theorem weave_perm (perm : ps.Perm qs) (first : weave s ps policy = .ok a) (second : weave s qs policy = .ok b) : a = b := by
  obtain ⟨unique,rfl⟩ := successful_splice first
  rw [(successful_splice second).2,ordered_perm perm unique]

theorem weave_preserves (closed : Aligned (ClosedDecl api (ordered ps)) s api.functions)
    (success : weave s ps policy = .ok program) : ProgramWT api program := by
  rw [(successful_splice success).2]; exact splice_preserves closed

end Faux.B.W
