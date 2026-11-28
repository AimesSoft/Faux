import Std

namespace Cost

abbrev Path := List Nat
abbrev Mask := Path → Bool

inductive Kind where
  | seq | branch | loop | leaf
  deriving DecidableEq, Repr

structure Tree where
  edges : List Path
  unique : edges.Nodup
  nonroot : [] ∉ edges
  closed : ∀ index parent, index :: parent ∈ edges → parent = [] ∨ parent ∈ edges
  kind : Path → Kind
  internal : ∀ index parent, index :: parent ∈ edges → kind parent ≠ .leaf

structure Run (tree : Tree) where
  visits : Path → Nat
  oneCall : visits [] = 1
  reachable : ∀ index parent, index :: parent ∈ tree.edges → visits parent = 0 → visits (index :: parent) = 0
  structured : ∀ index parent, index :: parent ∈ tree.edges → tree.kind parent ≠ .loop →
    visits (index :: parent) ≤ visits parent
  own : Path → Nat
  patchBody : Path → Nat
  handoff : Path → Nat
  transfer : Nat
  loss : Path → Nat

def bill (edges : List Path) (mask : Mask) (price : Path → Nat) :=
  ((edges.filter mask).map price).sum

def weight (run : Run tree) (edge : Path) := run.visits edge * (run.transfer + run.loss edge)

def cost (run : Run tree) (patches version : Mask) :=
  (([] :: tree.edges).map (fun node => run.visits node * run.own node)).sum +
  bill tree.edges patches (fun node => run.visits node * (run.patchBody node + run.handoff node)) +
  bill tree.edges version (weight run)

def ideal (run : Run tree) (patches : Mask) := cost run patches patches
def singleton (target : Path) : Mask := (· == target)
def beta (target : Path) : Mask := singleton target

def Attains (run : Run tree) (patches version : Mask) : Prop :=
  (∀ edge ∈ tree.edges, patches edge = true → version edge = true) ∧
  cost run patches version = ideal run patches

theorem beta_single_exact (run : Run tree) (target : Path) :
    cost run (singleton target) (beta target) = ideal run (singleton target) := rfl

def extend (patches extra : Mask) : Mask := fun edge => patches edge || extra edge

theorem cost_extend (run : Run tree) (patches extra : Mask)
    (disjoint : ∀ edge, patches edge = true → extra edge = false) :
    cost run patches (extend patches extra) = ideal run patches + bill tree.edges extra (weight run) := by
  have splitBill (edges : List Path) : bill edges (extend patches extra) (weight run) =
      bill edges patches (weight run) + bill edges extra (weight run) := by
    induction edges with
    | nil => simp [bill]
    | cons edge rest ih =>
      cases hp : patches edge <;> cases he : extra edge <;>
        simp_all [bill, extend, Nat.add_assoc, Nat.add_left_comm]
  unfold ideal cost
  rw [splitBill]; omega

theorem ideal_minimum (run : Run tree) (patches version : Mask)
    (covers : ∀ edge ∈ tree.edges, patches edge = true → version edge = true) :
    ideal run patches ≤ cost run patches version := by
  unfold ideal cost
  apply Nat.add_le_add_left
  generalize tree.edges = edges at covers ⊢
  induction edges with
  | nil => simp [bill]
  | cons edge rest ih =>
    have tailBound := ih (fun node member => covers node (List.mem_cons_of_mem _ member))
    have headCover := covers edge (List.mem_cons_self ..)
    cases hp : patches edge <;> cases hv : version edge <;> simp_all [bill] <;> omega

def ancestorExtra (target : Path) : Mask := fun edge => edge != target && edge.isSuffixOf target
def alpha (target : Path) := extend (singleton target) (ancestorExtra target)

theorem alpha_path_exact (run : Run tree) (target : Path) :
    cost run (singleton target) (alpha target) = ideal run (singleton target) +
      bill tree.edges (ancestorExtra target) (weight run) := by
  apply cost_extend
  simp [singleton, ancestorExtra]

def outside (tree : Tree) : Path → Bool
  | [] => true
  | _ :: parent => outside tree parent && tree.kind parent != .loop

def hybridExtra (tree : Tree) (target : Path) : Mask := fun edge =>
  ancestorExtra target edge && outside tree edge
def hybrid (tree : Tree) (target : Path) := extend (singleton target) (hybridExtra tree target)
def outsideDepth (tree : Tree) (target : Path) := (tree.edges.filter (hybridExtra tree target)).length

private theorem outside_once (run : Run tree) (edge : Path) (valid : edge = [] ∨ edge ∈ tree.edges)
    (hout : outside tree edge = true) : run.visits edge ≤ 1 := by
  induction edge with
  | nil => simp [run.oneCall]
  | cons index parent ih =>
    simp [outside] at hout
    have he := valid.resolve_left (by simp)
    exact Nat.le_trans (run.structured index parent he hout.2) (ih (tree.closed index parent he) hout.1)

private theorem sum_bound (edges : List Path) (price : Path → Nat) (cap : Nat)
    (bound : ∀ edge ∈ edges, price edge ≤ cap) : (edges.map price).sum ≤ edges.length * cap := by
  induction edges with
  | nil => simp
  | cons edge rest ih =>
    simp only [List.map_cons, List.sum_cons, List.length_cons, Nat.succ_mul]
    have := ih (fun node hn => bound node (by simp [hn]))
    have := bound edge (by simp)
    omega

theorem hybrid_single_bound (run : Run tree) (target : Path) (cap : Nat)
    (lossBound : ∀ edge ∈ tree.edges, run.loss edge ≤ cap) :
    cost run (singleton target) (hybrid tree target) ≤ ideal run (singleton target) +
      outsideDepth tree target * (run.transfer + cap) := by
  unfold hybrid
  rw [cost_extend run _ _ (by simp [singleton, hybridExtra, ancestorExtra])]
  apply Nat.add_le_add_left
  apply sum_bound
  intro edge he
  obtain ⟨valid, openEdge⟩ := List.mem_filter.mp he
  have once := outside_once run edge (.inr valid) (Bool.and_eq_true_iff.mp openEdge).2
  simpa [weight] using Nat.mul_le_mul once (Nat.add_le_add_left (lossBound edge valid) run.transfer)

def fallback (targets : List Path) : Mask := fun edge => targets.any (edge.isSuffixOf ·)

def lcaFrom (targets : List Path) : Path → Path
  | [] => []
  | index :: parent => if targets.all ((index :: parent).isSuffixOf ·) then index :: parent
      else lcaFrom targets parent

theorem lca_spec (targets : List Path) (first : Path) :
    (lcaFrom targets first <:+ first) ∧ (∀ node ∈ targets, lcaFrom targets first <:+ node) ∧
    ∀ other, other <:+ first → (∀ node ∈ targets, other <:+ node) → other <:+ lcaFrom targets first := by
  induction first with
  | nil => simp [lcaFrom]
  | cons index parent ih =>
    simp only [lcaFrom]; split <;> rename_i test
    · exact ⟨List.suffix_rfl, by simpa using test, fun _ ho _ => ho⟩
    · refine ⟨List.suffix_cons_iff.mpr (.inr ih.1), ih.2.1, fun other ho common => ?_⟩
      apply ih.2.2 other _ common
      rcases List.suffix_cons_iff.mp ho with eq | hp
      · subst other; exact False.elim (test (by simpa using common))
      · exact hp

theorem multi_locality (first : Path) (rest : List Path) (version : Mask)
    (pathOnly : ∀ edge, version edge = true → fallback (first :: rest) edge = true)
    (edge : Path) (opened : version edge = true) (_extra : edge ∉ first :: rest) :
    edge <:+ lcaFrom rest first ∨ lcaFrom rest first <:+ edge := by
  obtain ⟨node, hn, ha⟩ := List.any_eq_true.mp (pathOnly edge opened)
  have spec := lca_spec rest first
  have common : lcaFrom rest first <:+ node := (List.mem_cons.mp hn).elim
    (fun eq => eq ▸ spec.1) (spec.2.1 node)
  exact List.suffix_or_suffix_of_suffix (List.isSuffixOf_iff_suffix.mp ha) common

end Cost
