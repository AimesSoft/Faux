import Cost.Model

namespace Cost

def star (count : Nat) : Tree where
  edges := (List.range count).map ([·])
  unique := by simpa [List.Nodup, List.pairwise_map] using (List.nodup_range (n := count))
  nonroot := by simp
  closed := by simp; grind
  kind node := if node.isEmpty then .seq else .leaf
  internal := by simp

def unitRun (tree : Tree) : Run tree where
  visits _ := 1
  oneCall := rfl
  reachable := by simp
  structured := by simp
  own _ := 0
  patchBody _ := 0
  handoff _ := 0
  transfer := 1
  loss _ := 0

private theorem unit_bill (edges : List Path) (mask : Mask) :
    bill edges mask (fun _ => 1) = (edges.filter mask).length := by
  induction edges with
  | nil => rfl
  | cons edge rest ih => cases test : mask edge <;> simp_all [bill, Nat.add_comm]

theorem unit_attains_iff (tree : Tree) (patches version : Mask) :
    Attains (unitRun tree) patches version ↔ ∀ edge ∈ tree.edges, version edge = patches edge := by
  have value : weight (unitRun tree) = (fun _ => 1) := rfl
  simp only [Attains, ideal, cost, Nat.add_right_inj, value, unit_bill]
  constructor
  · rintro ⟨covers, equal⟩
    have filtered : (tree.edges.filter version).filter patches = tree.edges.filter patches := by
      rw [List.filter_filter]; apply List.filter_congr
      intro edge he; cases test : patches edge <;> simp [test, covers edge he]
    have full := List.length_filter_eq_length_iff.mp (filtered ▸ equal.symm :
      ((tree.edges.filter version).filter patches).length = (tree.edges.filter version).length)
    intro edge he
    cases hp : patches edge <;> cases hv : version edge <;> try rfl
    · have := full edge (List.mem_filter.mpr ⟨he, hv⟩); simp_all
    · simp_all
  · intro agree
    exact ⟨fun edge he hp => (agree edge he).trans hp, congrArg List.length (List.filter_congr agree)⟩

def setBit (mask : Mask) (key : Path) (bit : Bool) : Mask := fun edge =>
  if edge = key then bit else mask edge

def catalog : List Path → List Mask
  | [] => [fun _ => false]
  | edge :: rest => (catalog rest).map (setBit · edge false) ++ (catalog rest).map (setBit · edge true)

private def Complete (edges : List Path) (versions : List Mask) :=
  ∀ patches : Mask, ∃ version ∈ versions, ∀ edge ∈ edges, version edge = patches edge

private theorem catalog_complete (edges : List Path) : Complete edges (catalog edges) := by
  induction edges with
  | nil => simp [Complete, catalog]
  | cons edge rest ih =>
    intro patches
    obtain ⟨base, member, agree⟩ := ih patches
    refine ⟨setBit base edge (patches edge), ?_, ?_⟩
    · cases patches edge <;> simp only [catalog, List.mem_append, List.mem_map]
      · exact Or.inl ⟨base, member, rfl⟩
      · exact Or.inr ⟨base, member, rfl⟩
    · intro node hn; by_cases eq : node = edge
      · simp [setBit, eq]
      · simpa [setBit, eq] using agree node ((List.mem_cons.mp hn).resolve_left eq)

private theorem catalog_length (edges : List Path) : (catalog edges).length = 2 ^ edges.length := by
  induction edges with
  | nil => rfl
  | cons edge rest ih => simp [catalog, ih, Nat.pow_succ, Nat.mul_two]

private theorem complete_lower (edges : List Path) (unique : edges.Nodup) (versions : List Mask)
    (covers : Complete edges versions) : 2 ^ edges.length ≤ versions.length := by
  induction edges generalizing versions with
  | nil => obtain ⟨_, h, _⟩ := covers (fun _ => false); exact List.length_pos_of_mem h
  | cons edge rest ih =>
    have half (bit : Bool) : 2 ^ rest.length ≤ (versions.filter (fun mask => mask edge == bit)).length := by
      apply ih (List.nodup_cons.mp unique).2
      intro patches
      obtain ⟨version, member, agree⟩ := covers (setBit patches edge bit)
      refine ⟨version, List.mem_filter.mpr ⟨member, ?_⟩, ?_⟩
      · simpa [setBit] using agree edge (by simp)
      · intro node hn
        have ne : node ≠ edge := fun eq => (List.nodup_cons.mp unique).1 (eq ▸ hn)
        simpa [setBit, ne] using agree node (List.mem_cons_of_mem _ hn)
    have partition (xs : List Mask) : (xs.filter (fun mask => mask edge == false)).length +
        (xs.filter (fun mask => mask edge == true)).length = xs.length := by
      induction xs with
      | nil => rfl
      | cons mask tail step => cases test : mask edge <;> simp_all <;> omega
    have := half false; have := half true; have := partition versions
    simp only [List.length_cons, Nat.pow_succ]; omega

def CoversStar (count : Nat) (versions : List Mask) := ∀ patches : Mask,
  ∃ version ∈ versions, Attains (unitRun (star count)) patches version

theorem star_min_versions (count : Nat) :
    (∀ versions, CoversStar count versions → 2 ^ count ≤ versions.length) ∧
    ∃ versions, CoversStar count versions ∧ versions.length = 2 ^ count := by
  have equiv (versions) : CoversStar count versions ↔ Complete (star count).edges versions := by
    simp only [CoversStar, Complete, unit_attains_iff]
  constructor
  · intro versions allMasks
    simpa [star] using complete_lower _ (star count).unique versions ((equiv _).mp allMasks)
  · exact ⟨_, (equiv _).mpr (catalog_complete _), by simpa [star] using catalog_length (star count).edges⟩

theorem polynomial_misses (coeff degree : Nat) (versions : Nat → List Mask)
    (budget : ∀ count, (versions count).length ≤ coeff * count ^ degree) :
    ∃ count patches, ∀ version ∈ versions count, ¬ Attains (unitRun (star count)) patches version := by
  let scale := 2 * degree + coeff + 2
  let count := 2 ^ (scale + scale)
  have small : scale ≤ 2 ^ scale := Nat.le_of_lt (Nat.lt_two_pow_self)
  have sq : scale * scale ≤ count := by simpa [count, Nat.pow_add] using Nat.mul_le_mul small small
  have gap : coeff + (scale + scale) * degree < scale * scale := by
    dsimp [scale]; grind
  have coeffBound : coeff ≤ 2 ^ coeff := Nat.le_of_lt Nat.lt_two_pow_self
  have tooFew : coeff * count ^ degree < 2 ^ count := by
    calc
      _ ≤ 2 ^ coeff * count ^ degree := Nat.mul_le_mul_right _ coeffBound
      _ = 2 ^ (coeff + (scale + scale) * degree) := by simp [count, Nat.pow_add, Nat.pow_mul]
      _ < _ := Nat.pow_lt_pow_of_lt (by decide) (Nat.lt_of_lt_of_le gap sq)
  have missing : ¬ CoversStar count (versions count) := fun h =>
    (Nat.not_le_of_gt tooFew) (Nat.le_trans ((star_min_versions count).1 _ h) (budget count))
  simp only [CoversStar, Classical.not_forall, not_exists, not_and] at missing
  exact ⟨count, missing⟩

end Cost
