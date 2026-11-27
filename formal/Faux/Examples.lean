import Faux.Frame

namespace Faux.Examples
def readOld (value : Val) (path : Path) (edits : List Edit) : Option Val := do
  let state := Exec.init value
  let loc ← capture (fun addr => getSlot addr state.slots) 0 path
  (edits.foldl Exec.apply state).resolve 0 loc
def top (action : Action) : Edit := ⟨[], action⟩

theorem equalArray : let arr := sequence [basic 7];
    readOld arr [.idx 0] [] = some (basic 7) ∧ readOld arr [] [top (.assign arr)] = some arr ∧
    readOld arr [.idx 0] [top (.assign arr)] = none := by decide

theorem tagCycle : let value := variant "A" (basic 4); let edits := [top (.setTag "B" (basic 4)), top (.setTag "A" (basic 4))];
    readOld value [.arm "A"] [] = some (basic 4) ∧ readOld value [] edits = some value ∧
    readOld value [.arm "A"] edits = none := by decide

def record (num : Nat) := product [("xs", sequence [basic num]), ("v", variant "A" (basic num))]
theorem recordAssign : let edits := [top (.assign (record 9))];
    readOld (record 3) [.field "xs"] edits = some (sequence [basic 9]) ∧
    readOld (record 3) [.field "xs", .idx 0] [] = some (basic 3) ∧
    readOld (record 3) [.field "xs", .idx 0] edits = none ∧
    readOld (record 3) [.field "v", .arm "A"] edits = some (basic 9) := by decide

theorem appendInsert : let arr := sequence [basic 3, basic 4]; let grow := [top (.append (basic 5))];
    readOld arr [.idx 0] grow = some (basic 3) ∧ readOld arr [.idx 1] grow = some (basic 4) ∧
    readOld arr [.idx 0] (grow ++ [top (.insertSeq 0 (basic 6))]) = none ∧
    readOld arr [.idx 1] (grow ++ [top (.insertSeq 0 (basic 6))]) = none := by decide

theorem reinsertKey : let value := family [(8, basic 1)]; let edits := [top (.eraseKey 8), top (.insertKey 8 (basic 1))];
    readOld value [.key 8] [] = some (basic 1) ∧ readOld value [] edits = some value ∧
    readOld value [.key 8] edits = none := by decide

-- Stronger, false statement: a handle from an abandoned sibling history can be safely reinjected.
theorem escapedBranch : let start := Exec.init (sequence []);
    let left := start.apply (top (.append (basic 1))); let right := start.apply (top (.append (basic 2)));
    (do let loc ← capture (fun addr => getSlot addr left.slots) 0 [.idx 0]; right.resolve 0 loc) = some (basic 2) := by decide

end Faux.Examples
