import Cost.Counting

namespace Cost

def outerNest (tree : Tree) : Path → Option Path
  | [] => none
  | _ :: parent => (outerNest tree parent).orElse fun _ =>
      if tree.kind parent = .loop then some parent else none

def subtreeSize (tree : Tree) (root : Path) :=
  (([] :: tree.edges).filter (root.isSuffixOf ·)).length

def shellSize (tree : Tree) (edge : Path) := subtreeSize tree edge.tail - subtreeSize tree edge

structure Stock where
  versions : Nat
  volume : Nat
  deriving Repr, DecidableEq

def shells (tree : Tree) (used : Mask) : Stock :=
  let keys := tree.edges.filter used
  ⟨keys.length, (keys.map (shellSize tree)).sum⟩

def sites (tree : Tree) (eligible : Mask) := tree.edges.filter eligible

def alphaStock (tree : Tree) (eligible : Mask) := shells tree (fallback (sites tree eligible))

def betaStock (tree : Tree) (eligible : Mask) : Stock :=
  let count := (sites tree eligible).length
  ⟨count, count * (tree.edges.length + 1)⟩

def nestStock (tree : Tree) (eligible : Mask) : Stock :=
  let roots := (sites tree eligible).filterMap (outerNest tree)
  ⟨roots.length, (roots.map (subtreeSize tree)).sum⟩

def hybridStock (tree : Tree) (eligible : Mask) : Stock :=
  let shared := shells tree fun edge => outside tree edge && fallback (sites tree eligible) edge
  let special := nestStock tree eligible
  ⟨shared.versions + special.versions, shared.volume + special.volume⟩

theorem alpha_version_bound (tree : Tree) (eligible : Mask) :
    (alphaStock tree eligible).versions ≤ tree.edges.length := List.length_filter_le ..

theorem alpha_all_versions (tree : Tree) :
    (alphaStock tree (fun _ => true)).versions = tree.edges.length := by
  apply List.length_filter_eq_length_iff.mpr
  intro edge he
  exact List.any_eq_true.mpr ⟨edge, by simpa [sites] using he, by simp⟩

def loopTree : Tree where
  edges := [[0], [0,0]]
  unique := by decide
  nonroot := by decide
  closed := by simp; grind
  kind node := if node = [] then .loop else if node = [0] then .branch else .leaf
  internal := by simp; grind

def loopRun (laps transfer loss : Nat) : Run loopTree where
  visits node := if node = [] then 1 else if node = [0] then laps else min 1 laps
  oneCall := rfl
  reachable := by simp [loopTree]; grind
  structured := by simp [loopTree]; grind
  own _ := 1
  patchBody _ := 2
  handoff _ := 1
  transfer := transfer
  loss _ := loss

theorem alpha_loop_linear (laps transfer loss : Nat) :
    let run := loopRun laps transfer loss
    cost run (singleton [0,0]) (alpha [0,0]) = ideal run (singleton [0,0]) + laps * (transfer + loss) := by
  apply (alpha_path_exact ..).trans
  rfl

def nestedTree : Tree where
  edges := [[0], [0,0], [0,0,0], [1]]
  unique := by decide
  nonroot := by decide
  closed := by simp; grind
  kind node := if node = [] then .seq else if node = [0] ∨ node = [0,0] then .loop else .leaf
  internal := by simp; grind

def inventory (tree : Tree) : List Stock :=
  [alphaStock tree (fun _ => true), betaStock tree (fun _ => true), hybridStock tree (fun _ => true)]

example : inventory (star 3) = [⟨3,9⟩, ⟨3,12⟩, ⟨3,9⟩] := by decide
example : inventory loopTree = [⟨2,2⟩, ⟨2,6⟩, ⟨2,6⟩] := by decide
example : inventory nestedTree = [⟨4,8⟩, ⟨4,20⟩, ⟨4,12⟩] := by decide

end Cost
