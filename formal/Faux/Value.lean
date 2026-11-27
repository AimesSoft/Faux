import Std

namespace Faux

inductive Step where
  | field (name : String) | arm (tag : String) | key (name : Nat) | idx (index : Nat)
  deriving DecidableEq, Repr
abbrev Path := List Step

inductive Cell where
  | basic (payload : Nat) | product | variant (tag : String) | family | sequence (length : Nat)
  deriving DecidableEq, Repr

abbrev Val := List (Path × Cell)

def under (path : Path) (value : Val) : Val := value.map fun (tail, cell) => (path ++ tail, cell)
def basic (payload : Nat) : Val := [([], .basic payload)]
def product (fields : List (String × Val)) : Val :=
  ([], .product) :: fields.flatMap fun (name, val) => under [.field name] val
def variant (tag : String) (payload : Val) : Val := ([], .variant tag) :: under [.arm tag] payload
def family (items : List (Nat × Val)) : Val :=
  ([], .family) :: items.flatMap fun (key, val) => under [.key key] val
def sequence (items : List Val) : Val :=
  ([], .sequence items.length) :: items.zipIdx.flatMap fun (val, index) => under [.idx index] val

def strip : Path → Path → Option Path
  | [], rest => some rest
  | _ :: _, [] => none
  | first :: pre, head :: path => if first = head then strip pre path else none

theorem strip_some {pre path rest : Path} : strip pre path = some rest ↔ path = pre ++ rest := by
  induction pre generalizing path with
  | nil => simp [strip]
  | cons head tail ih => cases path <;> simp [strip, ih] <;> grind

def view (pre : Path) (value : Val) : Val :=
  value.filterMap fun (path, cell) => (strip pre path).map (·, cell)
def graft (pre : Path) (old new : Val) : Val :=
  old.filter (fun item => (strip pre item.1).isNone) ++ under pre new

def getSlot (path : Path) : List (Path × α) → Option α
  | [] => none
  | (head, val) :: tail => if path = head then some val else getSlot path tail
def header (value : Val) (path : Path) := getSlot path value

inductive Action where
  | assign (val : Val)
  | overwriteSeq (index : Nat) (val : Val) | append (val : Val)
  | insertSeq (index : Nat) (val : Val) | eraseSeq (index : Nat) | replaceSeq (items : List Val)
  | overwriteKey (key : Nat) (val : Val) | insertKey (key : Nat) (val : Val)
  | eraseKey (key : Nat) | replaceKeys (items : List (Nat × Val))
  | setTag (tag : String) (payload : Val)

structure Edit where
  target : Path
  action : Action

structure Change where
  value : Val
  keeps : Path → Bool
  zone : Option Path

structure Patch where
  zone : Path
  piece : Val
  retains : Path → Bool

def Patch.finish (patch : Patch) (old : Val) : Change :=
  ⟨graft patch.zone old patch.piece, fun path => (strip patch.zone path).elim true patch.retains, some patch.zone⟩

def staticPath (rest : Path) := rest.all fun step => match step with
  | .field _ | .arm _ => true | _ => false

def replace (pre : Path) (new : Val) : Patch := ⟨pre, new, staticPath⟩

def shiftSeq (items : Val) (index : Nat) (insert : Bool) : Val := items.filterMap fun entry =>
  match entry with
  | (.idx pos :: tail, cell) =>
    if pos < index then some entry else if insert then some (.idx (pos+1) :: tail, cell)
    else if pos = index then none else some (.idx (pos-1) :: tail, cell)
  | _ => none

def resize (pre : Path) (old : Val) (len index : Nat) (extra : Option Val) : Patch :=
  let block := ([], Cell.sequence (if extra.isSome then len+1 else len-1)) ::
    (shiftSeq (view pre old) index extra.isSome ++ extra.elim [] (under [.idx index]))
  ⟨pre, block, fun path => match path with
    | .idx pos :: _ => pos < index | _ => true⟩

def compileEdit (edit : Edit) (old : Val) : Option Patch := do
  let pre := edit.target
  let cell ← header old pre
  match edit.action, cell with
  | .assign val, _ => return replace pre val
  | .replaceSeq items, .sequence _ => return replace pre (sequence items)
  | .replaceKeys items, .family => return replace pre (family items)
  | .setTag tag val, .variant _ => return replace pre (variant tag val)
  | .overwriteSeq index val, .sequence len =>
    guard (index < len); return replace (pre ++ [.idx index]) val
  | .append val, .sequence len => return resize pre old len len (some val)
  | .insertSeq index val, .sequence len =>
    guard (index ≤ len); return resize pre old len index (some val)
  | .eraseSeq index, .sequence len => guard (index < len); return resize pre old len index none
  | .overwriteKey key val, .family =>
    let addr := pre ++ [.key key]; guard ((header old addr).isSome); return replace addr val
  | .insertKey key val, .family =>
    let addr := pre ++ [.key key]; guard ((header old addr).isNone)
    return ⟨pre, graft [.key key] (view pre old) val, fun _ => true⟩
  | .eraseKey key, .family =>
    let addr := pre ++ [.key key]; guard ((header old addr).isSome)
    return ⟨pre, graft [.key key] (view pre old) [], fun path => (strip [.key key] path).isNone⟩
  | _, _ => none

def transition (old : Val) (edit : Edit) : Change :=
  match compileEdit edit old with
  | some patch => patch.finish old
  | none => ⟨old, fun _ => true, none⟩

theorem strip_none {pre path : Path} : strip pre path = none ↔ ¬ pre <+: path := by
  cases found : strip pre path with
  | none =>
    simp only [true_iff]; rintro ⟨rest, rfl⟩
    have := strip_some.mpr (rfl : pre ++ rest = pre ++ rest); rw [found] at this; contradiction
  | some rest => simp [strip_some.mp found]

theorem header_frame (outside : ¬ write <+: addr) : header (graft write old new) addr = header old addr := by
  have base : getSlot addr (under write new) = none := by
    induction new with
    | nil => rfl
    | cons entry tail ih =>
      have ne : addr ≠ write ++ entry.1 := fun eq => outside ⟨_, eq.symm⟩
      simpa [under, getSlot, ne] using ih
  induction old with
  | nil => simpa [header, graft, getSlot] using base
  | cons entry tail ih =>
    obtain ⟨path, cell⟩ := entry
    by_cases same : addr = path
    · subst path; simp [header, graft, strip_none.mpr outside, getSlot]
    · cases h : strip write path <;> simpa [header, graft, h, getSlot, same] using ih

end Faux
