import Std

/-!
# Execution model and conservative kill sets

A total, witness-checking model of `exec/src/model.rs` (Cell::make, Cell::value,
Cell::assign, World::write/put/resize/reorder and entity operations) and
`mid/src/kill.rs` (Areas, Patterns, Reach and KillSet::hits). No axioms are used;
unsuccessful or ill-typed dynamic operations return `none`.

Totalizations: recursive layouts are guarded by a structural visited list, which
conservatively kills a whole record subtree on a layout cycle. Registry maps
retain their String-keyed Rust body and `Step.registryKey` representation.
-/

namespace Faux.Mid

noncomputable section

/-- `exec/src/model.rs:6-12`. -/
inductive Root where
  | resource (name : String)
  | component (entity : Nat) (name : String) (stamp : Nat)
  | local (owner : Nat) (stamp : Nat)
  deriving DecidableEq, Repr

/-- Projections (`model.rs:12-19`); the brief's `key` is the numeric map key. -/
inductive Step where
  | field (name : String)
  | case (tag : String)
  | index (index : Nat)
  | key (key : Nat)
  | registryKey (key : String)
  deriving DecidableEq, Repr

/-- Unwitnessed position (`kill.rs:24-30`). -/
structure Position where
  root : Root
  path : List Step
  deriving DecidableEq, Repr

/-- Witnessed position (`model.rs:20-24`). -/
structure Place where
  root : Root
  path : List (Step × Nat)
  deriving DecidableEq, Repr

/-- Stamp-free observed values (`model.rs:131-154`). -/
inductive Value where
  | scalar (n : Nat)
  | record (fields : List (String × Value))
  | sum (tag : String) (data : Value)
  | array (items : List Value)
  | map (entries : List (Nat × Value))
  | registryMap (entries : List (String × Value))
  deriving Repr

/-- Layouts (`model.rs:76-127`); all scalar layouts share `scalar`. -/
inductive Layout where
  | scalar
  | record (fields : List (String × Layout))
  | sum (arms : List (String × Layout))
  | array (item : Layout)
  | fixedArray (item : Layout) (size : Nat)
  | map (item : Layout)
  | registryMap (item : Layout)
  deriving Repr

mutual
  inductive Body where
    | scalar (n : Nat)
    | record (fields : List (String × Cell))
    | sum (tag : String) (data : Cell)
    | array (items : List Cell)
    | map (entries : List (Nat × Cell))
    | registryMap (entries : List (String × Cell))

  structure Cell where
    stamp : Nat
    body : Body
end

/-- The execution world (`model.rs:180-185`). Sorted lists model BTreeMap/BTreeSet. -/
structure World where
  roots : List (Root × Cell)
  clock : Nat
  entities : List Nat
  born : Nat


open World

/-- Recursively discard stamps (`Cell::value`, model.rs:131-154). -/
def Body.view (body : Body) : Value :=
  Body.rec
    (motive_2 := fun _ => Value)
    (motive_3 := fun _ => List (String × Value))
    (motive_4 := fun _ => List Value)
    (motive_5 := fun _ => List (Nat × Value))
    (motive_6 := fun _ => String × Value)
    (motive_7 := fun _ => Nat × Value)
    (fun n => .scalar n)
    (fun _ ih => .record ih)
    (fun tag _ ih => .sum tag ih)
    (fun _ ih => .array ih)
    (fun _ ih => .map ih)
    (fun _ ih => .registryMap ih)
    (fun _ _ ih => ih)
    []
    (fun _ _ head tail => head :: tail)
    []
    (fun _ _ head tail => head :: tail)
    []
    (fun _ _ head tail => head :: tail)
    (fun name _ ih => (name, ih))
    (fun key _ ih => (key, ih))
    body

def Cell.view (cell : Cell) : Value := cell.body.view

/-- Structural size used only to bound recursive assignment. -/
def bodySize (body : Body) : Nat :=
  Body.rec
    (motive_2 := fun _ => Nat)
    (motive_3 := fun _ => Nat)
    (motive_4 := fun _ => Nat)
    (motive_5 := fun _ => Nat)
    (motive_6 := fun _ => Nat)
    (motive_7 := fun _ => Nat)
    (fun _ => 1)
    (fun _ ih => 1 + ih)
    (fun _ _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    (fun _ _ ih => ih)
    0
    (fun _ _ head tail => head + tail)
    0
    (fun _ _ head tail => head + tail)
    0
    (fun _ _ head tail => head + tail)
    (fun _ _ ih => ih)
    (fun _ _ ih => ih)
    body

/-- Find a direct child (`Cell::child`, model.rs:167-178). -/
def Body.child (body : Body) (step : Step) : Option Cell :=
  match body, step with
  | .record fields, .field name =>
      match fields.find? (fun (entry : String × Cell) => entry.1 = name) with
      | some entry => some entry.2 | none => none
  | .sum tag data, .case other => if tag = other then some data else none
  | .array items, .index i => items[i]?
  | .map entries, .key key =>
      match entries.find? (fun (entry : Nat × Cell) => entry.1 = key) with
      | some entry => some entry.2 | none => none
  | .registryMap entries, .registryKey key =>
      match entries.find? (fun (entry : String × Cell) => entry.1 = key) with
      | some entry => some entry.2 | none => none
  | _, _ => none

def Cell.child (cell : Cell) (step : Step) : Option Cell := cell.body.child step

def rootCellEntries : List (Root × Cell) → Root → Option Cell
  | [], _ => none
  | (r, cell) :: entries, root =>
      if r = root then some cell else rootCellEntries entries root

def rootCell (w : World) (root : Root) : Option Cell := rootCellEntries w.roots root

def resolveFrom (cell : Cell) : List (Step × Nat) → Option Cell
  | [] => some cell
  | (step, stamp) :: path => do
      let child ← cell.child step
      if child.stamp != stamp then none else resolveFrom child path

/-- Resolve every witnessed projection (`World::resolve`, model.rs:346-357). -/
def resolve (w : World) (p : Place) : Option Cell :=
  (rootCell w p.root).bind fun cell => resolveFrom cell p.path

/-- `resolve` projected to the stamp-free value. -/
def resolveView (w : World) (p : Place) : Option Value := (resolve w p).map Cell.view

/-! ## Cell allocation and assignment -/

def layoutSize (layout : Layout) : Nat :=
  Layout.rec (motive_2 := fun _ => Nat) (motive_3 := fun _ => Nat)
    1
    (fun _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    (fun _ _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    0
    (fun _ _ head tail => head + tail)
    (fun _ _ ih => ih)
    layout

/- Allocate a fresh tree in preorder (`Cell::make`, model.rs:76-129).
The second component is the updated allocation clock. -/
def valueSize (value : Value) : Nat :=
  Value.rec
    (motive_2 := fun _ => Nat)
    (motive_3 := fun _ => Nat)
    (motive_4 := fun _ => Nat)
    (motive_5 := fun _ => Nat)
    (motive_6 := fun _ => Nat)
    (fun _ => 1)
    (fun _ ih => 1 + ih)
    (fun _ _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    (fun _ ih => 1 + ih)
    0
    (fun _ _ head tail => head + tail)
    0
    (fun _ _ head tail => head + tail)
    0
    (fun _ _ head tail => head + tail)
    (fun _ _ ih => ih)
    (fun _ _ ih => ih)
    value

mutual
  def makeCell?Fuel : Nat → Value → Layout → Nat → Option (Cell × Nat)
    | 0, _, _, _ => none
    | fuel + 1, value, ty, clock =>
      match value, ty with
      | .scalar n, .scalar => some ({ stamp := clock + 1, body := .scalar n }, clock + 1)
      | .record values, .record fields => do
          let (cells, next) ← makeRecordCells fuel fields values (clock + 1)
          some ({ stamp := clock + 1, body := .record cells }, next)
      | .sum tag data, .sum arms => do
          let (_, ty) ← arms.find? fun entry => entry.1 = tag
          let (cell, next) ← makeCell?Fuel fuel data ty (clock + 1)
          some ({ stamp := clock + 1, body := .sum tag cell }, next)
      | .array values, .array ty => do
          let (items, next) ← makeArrayCells fuel values ty (clock + 1)
          some ({ stamp := clock + 1, body := .array items }, next)
      | .array values, .fixedArray ty size => do
          if values.length != size then none else
            let (items, next) ← makeArrayCells fuel values ty (clock + 1)
            some ({ stamp := clock + 1, body := .array items }, next)
      | .map values, .map ty => do
          let (entries, next) ← makeMapCells fuel values ty (clock + 1)
          some ({ stamp := clock + 1, body := .map entries }, next)
      | .registryMap values, .registryMap ty => do
          let (entries, next) ← makeRegistryCells fuel values ty (clock + 1)
          some ({ stamp := clock + 1, body := .registryMap entries }, next)
      | _, _ => none

  def makeRecordCells : Nat → List (String × Layout) → List (String × Value) →
      Nat → Option (List (String × Cell) × Nat)
    | 0, _, _, _ => none
    | fuel + 1, fields, values, clock =>
      match fields with
      | [] => some ([], clock)
      | (name, ty) :: fields => do
          let value ← values.find? fun entry => entry.1 = name
          let (cell, next) ← makeCell?Fuel fuel value.2 ty (clock + 1)
          let (rest, final) ← makeRecordCells fuel fields values next
          some ((name, cell) :: rest, final)

  def makeArrayCells : Nat → List Value → Layout → Nat → Option (List Cell × Nat)
    | 0, _, _, _ => none
    | fuel + 1, values, ty, clock =>
      match values with
      | [] => some ([], clock)
      | value :: values => do
          let (cell, next) ← makeCell?Fuel fuel value ty (clock + 1)
          let (rest, final) ← makeArrayCells fuel values ty next
          some (cell :: rest, final)

  def makeMapCells : Nat → List (Nat × Value) → Layout → Nat →
      Option (List (Nat × Cell) × Nat)
    | 0, _, _, _ => none
    | fuel + 1, values, ty, clock =>
      match values with
      | [] => some ([], clock)
      | (key, value) :: values => do
          let (cell, next) ← makeCell?Fuel fuel value ty (clock + 1)
          let (rest, final) ← makeMapCells fuel values ty next
          some ((key, cell) :: rest, final)

  def makeRegistryCells : Nat → List (String × Value) → Layout → Nat →
      Option (List (String × Cell) × Nat)
    | 0, _, _, _ => none
    | fuel + 1, values, ty, clock =>
      match values with
      | [] => some ([], clock)
      | (key, value) :: values => do
          let (cell, next) ← makeCell?Fuel fuel value ty (clock + 1)
          let (rest, final) ← makeRegistryCells fuel values ty next
          some ((key, cell) :: rest, final)
end

/-- Checked allocation; the wrapper chooses enough structural fuel. -/
def makeCell? (value : Value) (ty : Layout) (clock : Nat) : Option (Cell × Nat) :=
  makeCell?Fuel (valueSize value + layoutSize ty) value ty clock

/-- Total allocation wrapper. On well-formed values/layouts it is exactly `makeCell?`;
malformed inputs fall back to a scalar cell, while `apply` uses the checked version. -/
def makeCell (value : Value) (ty : Layout) (clock : Nat) : Cell × Nat :=
  (makeCell? value ty clock).getD ({ stamp := clock + 1, body := .scalar 0 }, clock + 1)

def assignGo : Nat → Cell → Cell → Cell
  | 0, dest, _ => dest
  | fuel + 1, dest, new =>
    { dest with body := match dest.body, new.body with
      | .record fields, .record rhs => .record (fields.map fun (name, cell) =>
          match rhs.find? fun entry => entry.1 = name with
          | some (_, value) => (name, assignGo fuel cell value)
          | none => (name, cell))
      | .sum tag data, .sum other value =>
          if tag = other then .sum tag (assignGo fuel data value) else new.body
      | _, body => body }

/-- Recursive assignment, always retaining the destination stamp (`model.rs:156-165`). -/
def Cell.assign (dest new : Cell) : Cell := assignGo (bodySize dest.body) dest new

/-- Replace a root, failing if absent (`BTreeMap` mutation). -/
def replaceRoot (w : World) (root : Root) (cell : Cell) : Option World :=
  if w.roots.any fun entry => entry.1 = root then
    some { w with roots := w.roots.map fun entry => if entry.1 = root then (root, cell) else entry }
  else none

/-- Update a direct child without relying on cell equality (duplicate bodies are legal). -/
def updateDirect (cell : Cell) (step : Step) (newChild : Cell) : Cell :=
  { cell with body := match cell.body, step with
    | .record fields, .field name => .record (fields.map fun entry =>
        if entry.1 = name then (name, newChild) else entry)
    | .sum tag data, .case other => if tag = other then .sum tag newChild else cell.body
    | .array items, .index index => .array (items.modify index (fun _ => newChild))
    | .map entries, .key key => .map (entries.map fun entry =>
        if entry.1 = key then (key, newChild) else entry)
    | .registryMap entries, .registryKey key => .registryMap (entries.map fun entry =>
        if entry.1 = key then (key, newChild) else entry)
    | body, _ => body }

/-- Rebuild a cell along a witnessed path, selecting children by `Step`. -/
def updatePath : Cell → List (Step × Nat) → Cell → Cell
  | cell, [], newCell => newCell
  | cell, (step, _) :: path, newCell =>
      match cell.body.child step with
      | none => cell
      | some child => updateDirect cell step (updatePath child path newCell)

/-- Update a witnessed location and propagate its new allocation clock. -/
def updateAt (w : World) (p : Place) (f : Cell → Nat → Option (Cell × Nat)) : Option World :=
  match resolve w p with
  | none => none
  | some cell => do
      let (newCell, next) ← f cell w.clock
      -- Resolve selects the edit target; rebuilding starts at the original root.
      -- Replacing the root by an update of `cell` would truncate every ancestor.
      let root := (rootCell w p.root).getD cell
      let w ← replaceRoot w p.root (updatePath root p.path newCell)
      some { w with clock := next }

/-! ## Edit application -/

/-- Edits from the brief, with allocation edits carrying raw Value + Layout. -/
inductive Edit where
  | nothing
  | everything (next : World)
  | store (site : Place) (layout : Layout) (value : Value)
  | push (site : Place) (layout : Layout) (value : Value)
  | pop (site : Place) (oldLength : Nat)
  | insert (site : Place) (index : Nat) (layout : Layout) (value : Value)
  | erase (site : Place) (index : Nat)
  | sort (site : Place)
  | clear (site : Place)
  | put (site : Place) (key : Nat) (layout : Layout) (value : Value)
  | putRegistry (site : Place) (key : String) (layout : Layout) (value : Value)
  | remove (site : Place) (key : Nat)
  | removeRegistry (site : Place) (key : String)
  | takeLocal (activation : Nat) (site : Place)
  | attach (entity : Nat) (name : String) (layout : Layout) (value : Value)
  | detach (entity : Nat) (name : String)
  | destroy (entity : Nat)
  | spawn
  -- World has no derived Repr; structural equality remains available.

def insertEntry (key : Nat) (cell : Cell) : List (Nat × Cell) → List (Nat × Cell)
  | [] => [(key, cell)]
  | (k, c) :: rest => if key ≤ k then (key, cell) :: (k, c) :: rest else (k, c) :: insertEntry key cell rest

/-- Map-entry assignment or insertion (`World::put`, model.rs:414-434). -/
def putEntry (entries : List (Nat × Cell)) (key : Nat) (newCell : Cell) : List (Nat × Cell) :=
  if entries.any fun entry => entry.1 = key then
    entries.map fun entry => if entry.1 = key then (key, entry.2.assign newCell) else entry
  else insertEntry key newCell entries

def mapRemove (entries : List (Nat × Cell)) (key : Nat) : List (Nat × Cell) :=
  entries.filter fun entry => entry.1 != key

def insertRegistryEntry (key : String) (cell : Cell) : List (String × Cell) → List (String × Cell)
  | [] => [(key, cell)]
  | (k, c) :: rest => if key ≤ k then (key, cell) :: (k, c) :: rest
                      else (k, c) :: insertRegistryEntry key cell rest

/-- Registry entry assignment/insertion, preserving Rust registry-map semantics. -/
def putRegistryEntry (entries : List (String × Cell)) (key : String) (newCell : Cell) : List (String × Cell) :=
  if entries.any fun entry => entry.1 = key then
    entries.map fun entry => if entry.1 = key then (key, entry.2.assign newCell) else entry
  else insertRegistryEntry key newCell entries

def registryRemove (entries : List (String × Cell)) (key : String) : List (String × Cell) :=
  entries.filter fun entry => entry.1 != key

/-- Find the current component root, ignoring its stamp (`World::component`). -/
def componentRoot (w : World) (entity : Nat) (name : String) : Option Root :=
  (w.roots.find? fun (root, _) => match root with
    | .component e k _ => e = entity && k = name
    | _ => false).map Prod.fst

def restampFromGo : List Cell → Nat → Nat → Option (List Cell × Nat)
  | [], _, clock => some ([], clock)
  | cell :: rest, 0, clock => do
      let (tail, next) ← restampFromGo rest 0 (clock + 1)
      some ({ cell with stamp := clock + 1 } :: tail, next)
  | cell :: rest, index + 1, clock => do
      let (tail, next) ← restampFromGo rest index clock
      some (cell :: tail, next)

/-- Restamp top-level cells from `index` onward, exactly as `resize` does. -/
def restampFrom (items : List Cell) (index : Nat) (clock : Nat) : Option (List Cell × Nat) :=
  restampFromGo items index clock

def insertCell (le : Cell → Cell → Bool) (x : Cell) : List Cell → List Cell
  | [] => [x]
  | y :: ys => if le x y then x :: y :: ys else y :: insertCell le x ys

/-- Scalar array ordering (`reorder`, model.rs:517-531). -/
def insertionSort (le : Cell → Cell → Bool) : List Cell → List Cell
  | [] => []
  | x :: xs => insertCell le x (insertionSort le xs)

def scalarValue : Cell → Option Nat
  | { body := .scalar n, .. } => some n
  | _ => none

def sortable (items : List Cell) : Bool := items.all fun c => (scalarValue c).isSome

def rootCompare : Root → Root → Ordering
  | .local oa sa, .local ob sb => match compare oa ob with | .eq => compare sa sb | o => o
  | .local _ _, _ => .lt
  | _, .local _ _ => .gt
  | .resource a, .resource b => compare a b
  | .resource _, _ => .lt
  | _, .resource _ => .gt
  | .component ea ka sa, .component eb kb sb =>
      match compare ea eb with
      | .eq => match compare ka kb with | .eq => compare sa sb | o => o
      | o => o

def rootLe (a b : Root) : Bool := rootCompare a b != .gt

def insertRoot (root : Root) (cell : Cell) : List (Root × Cell) → List (Root × Cell)
  | [] => [(root, cell)]
  | (r, c) :: rest => if rootLe root r then (root, cell) :: (r, c) :: rest
                      else (r, c) :: insertRoot root cell rest

def insertEntity (entity : Nat) : List Nat → List Nat
  | [] => [entity]
  | e :: rest => if e = entity then e :: rest
                 else if entity < e then entity :: e :: rest
                 else e :: insertEntity entity rest

/-- 旧 body 与写入布局同形：构造子一致，记录、和型当前分支和容器成员递归核对。
结构 fuel 只用于让检查成为普通递归函数；布局大小保证不会提前耗尽。 -/
def layoutMatchesGo : Nat → Body → Layout → Bool
  | 0, _, _ => false
  | fuel + 1, body, ty =>
    match body, ty with
    | .scalar _, .scalar => true
    | .record fields, .record expected => fields.all fun (name, cell) =>
        match expected.find? fun entry => entry.1 = name with
        | some (_, ty) => layoutMatchesGo fuel cell.body ty
        | none => false
    | .sum tag data, .sum arms =>
        match arms.find? fun entry => entry.1 = tag with
        | some (_, ty) => layoutMatchesGo fuel data.body ty
        | none => false
    | .array items, .array ty | .array items, .fixedArray ty _ =>
        items.all fun cell => layoutMatchesGo fuel cell.body ty
    | .map entries, .map ty =>
        entries.all fun entry => layoutMatchesGo fuel entry.2.body ty
    | .registryMap entries, .registryMap ty =>
        entries.all fun entry => layoutMatchesGo fuel entry.2.body ty
    | _, _ => false

def layoutMatches (body : Body) (ty : Layout) : Bool :=
  layoutMatchesGo (layoutSize ty) body ty

/-- Apply one edit with the interface's layout contract. Replacing an existing
body requires a matching layout; Nat allocation models unbounded u64. -/
def apply (w : World) : Edit → Option World
  | .nothing => some w
  | .everything next => if w.clock ≤ next.clock then some next else none
  | .store p ty value => do
      let (newCell, next) ← makeCell? value ty w.clock
      updateAt w p fun old _ => do
        if !layoutMatches old.body ty then none
        else some (old.assign newCell, next)
  | .push p ty value => do
      let (newCell, next) ← makeCell? value ty w.clock
      updateAt w p fun old _ => do
        match old.body with
        | .array items => some ({ old with body := .array (items ++ [newCell]) }, next)
        | _ => none
  | .pop p oldLength => updateAt w p fun old clock => do
      match old.body with
      | .array items =>
          if items.length != oldLength then none
          else some ({ old with body := .array items.dropLast }, clock)
      | _ => none
  | .insert p index ty value => do
      let (newCell, clock) ← makeCell? value ty w.clock
      updateAt w p fun old _ => do
        match old.body with
        | .array items =>
            if index > items.length then none else
            let (restamped, next) ← restampFrom (items.insertIdx index newCell) index clock
            some ({ old with body := .array restamped }, next)
        | _ => none
  | .erase p index => do
      updateAt w p fun old clock => do
        match old.body with
        | .array items =>
            if index ≥ items.length then none else
            let (restamped, next) ← restampFrom (items.eraseIdx index) index clock
            some ({ old with body := .array restamped }, next)
        | _ => none
  | .sort p =>
      updateAt w p fun old clock => do
        match old.body with
        | .array items =>
            if !sortable items then none else
            let (sorted, next) ← restampFrom (insertionSort (fun a b =>
              match scalarValue a, scalarValue b with
              | some a, some b => decide (a ≤ b)
              | _, _ => false) items) 0 clock
            some ({ old with body := .array sorted }, next)
        | _ => none
  | .clear p => updateAt w p (fun old clock => do
      match old.body with
      | .array _ => some ({ old with body := .array [] }, clock)
      | _ => none)
  | .put p key ty value => do
      let (newCell, next) ← makeCell? value ty w.clock
      updateAt w p fun old _ => do
        match old.body with
        | .map entries =>
            match entries.find? fun entry => entry.1 = key with
            | some entry =>
                if !layoutMatches entry.2.body ty then none
                else some ({ old with body := .map (putEntry entries key newCell) }, next)
            | none => some ({ old with body := .map (putEntry entries key newCell) }, next)
        | _ => none
  | .putRegistry p key ty value => do
      let (newCell, next) ← makeCell? value ty w.clock
      updateAt w p fun old _ => do
        match old.body with
        | .registryMap entries =>
            match entries.find? fun entry => entry.1 = key with
            | some entry =>
                if !layoutMatches entry.2.body ty then none
                else some ({ old with body := .registryMap (putRegistryEntry entries key newCell) }, next)
            | none => some ({ old with body := .registryMap (putRegistryEntry entries key newCell) }, next)
        | _ => none
  | .remove p key => updateAt w p (fun old clock => do
      match old.body with
      | .map entries => some ({ old with body := .map (mapRemove entries key) }, clock)
      | _ => none)
  | .removeRegistry p key => updateAt w p (fun old clock => do
      match old.body with
      | .registryMap entries => some ({ old with body := .registryMap (registryRemove entries key) }, clock)
      | _ => none)
  | .takeLocal activation p => do
      match p.root with
      | .local owner _ =>
          if owner != activation || !p.path.isEmpty then none else
          if w.roots.any fun entry => entry.1 = p.root then
            some { w with roots := w.roots.filter fun entry => entry.1 != p.root }
          else none
      | _ => none
  | .attach entity name ty value => do
      if !w.entities.contains entity then none else
      let (newCell, next) ← makeCell? value ty w.clock
      let roots := w.roots.filter fun (root, _) => match root with
        | .component e k _ => !(e = entity && k = name)
        | _ => true
      let root := Root.component entity name w.clock
      let roots := if roots.any fun entry => entry.1 = root then
        roots.map fun entry => if entry.1 = root then (root, newCell) else entry
      else insertRoot root newCell roots
      some { roots := roots, clock := next, entities := w.entities, born := w.born }
  | .detach entity name =>
      if !w.entities.contains entity then none else
      match componentRoot w entity name with
      | none => none
      | some root => some { w with roots := w.roots.filter fun entry => entry.1 != root }
  | .destroy entity =>
      some { w with
        entities := w.entities.filter (· != entity)
        roots := w.roots.filter fun (root, _) => match root with
          | .component e _ _ => e != entity
          | _ => true }
  | .spawn =>
      let next := w.born + 1
      some { w with born := next, entities := insertEntity next w.entities }

/-! ## Facts and observations -/

/-- Place facts carry their observations, so Val/Len/Tag preservation is meaningful. -/
inductive PlaceFact where
  | valid
  | len (n : Nat)
  | tag (name : String)
  | val (value : Value)
  deriving Repr

inductive Fact where
  | at (kind : PlaceFact) (place : Place)
  | installed (entity : Nat) (name : String)
  | alive (entity : Nat)
  | notAlive (entity : Nat)
  deriving Repr

def bodyLength : Body → Option Nat
  | .array items => some items.length
  | .map entries => some entries.length
  | .registryMap entries => some entries.length
  | _ => none

/-- Semantic truth of a fact.  `Valid` alone asserts existence; `Len`, `Tag`
and `Val` are conditional on the witnessed position still resolving. -/
def holds (w : World) : Fact → Prop
  | .at .valid p => ∃ c, resolve w p = some c
  | .at (.len n) p => ∀ c, resolve w p = some c → bodyLength c.body = some n
  | .at (.tag name) p => ∀ c, resolve w p = some c →
      match c.body with | .sum tag _ => tag = name | _ => False
  | .at (.val value) p => ∀ c, resolve w p = some c → Cell.view c = value
  | .installed entity name => (componentRoot w entity name).isSome
  | .alive entity => w.entities.contains entity
  | .notAlive entity => !w.entities.contains entity

/-- A root witness has been issued when it does not exceed the world's
allocation clock.  Resource roots carry no witness.  `model.rs:309-315` and
`model.rs:345-351` form component/local root witnesses from the clock before
`Cell::make` advances it (`model.rs:76-78`). -/
def rootIssued (w : World) (root : Root) : Prop :=
  match root with
  | .resource _ => True
  | .component _ _ stamp | .local _ stamp => stamp ≤ w.clock

/-- Every witness in a fact's position has already been issued.  Path witnesses
come from `World::project` (`model.rs:381-393`), which copies the stamp of an
existing cell; `Cell::make` (`model.rs:76-129`) issues every new cell by
advancing the same clock first.  Entity-only facts contain no witnesses. -/
def issued (w : World) : Fact → Prop
  | .at _ p => rootIssued w p.root ∧ ∀ entry ∈ p.path, entry.2 ≤ w.clock
  | .installed _ _ | .alive _ | .notAlive _ => True

/-! ## Conservative kill areas -/

/-- Fact bits (`kill.rs:51-73`). -/
structure Facts where
  valid : Bool
  len : Bool
  tag : Bool
  val : Bool
  deriving DecidableEq, Repr

namespace Facts

def has (f : Facts) (kind : PlaceFact) : Bool :=
  match kind with
  | .valid => f.valid
  | .len _ => f.len
  | .tag _ => f.tag
  | .val _ => f.val

def shape : Facts := ⟨true, true, true, false⟩
def all : Facts := ⟨true, true, true, true⟩

end Facts

inductive Pattern where
  | is (step : Step)
  | anyCase
  | anyMember
  | fromIndex (index : Nat)
  | last
  deriving DecidableEq, Repr

inductive Reach where
  | exact
  | subtree
  | ancestors
  deriving DecidableEq, Repr

structure Area where
  path : List Pattern
  reach : Reach
  facts : Facts
  deriving DecidableEq, Repr

structure KillSet where
  everything : Bool
  root : Option Root
  areas : List Area
  components : List (Nat × Option String)
  alive : List Nat
  notAlive : Bool
  popLength : Option Nat
  deriving DecidableEq, Repr

/-- Boolean alias queries (`kill.rs:75-98`). World/root-aware last and component
queries are necessary to inspect witnessed lengths and distinguish root kinds. -/
structure Alias where
  mayRoot : Root → Root → Bool
  mayOperand : Nat → Nat → Bool
  mayKeyName : String → String → Bool
  mayEntity : Nat → Nat → Bool
  mayReach : Nat → Nat → Bool
  mayLast : Option Nat → Nat → Bool
  mayComponent : Root → Nat → Option String → Bool

/-- Exact aliases. `mayLast oldLength index` uses Pop's metadata. -/
def exactAlias : Alias where
  mayRoot := fun a b => decide (a = b)
  mayOperand := fun a b => decide (a = b)
  mayKeyName := fun a b => decide (a = b)
  mayEntity := fun a b => decide (a = b)
  mayReach := fun index origin => decide (origin ≤ index)
  mayLast := fun oldLength index => match oldLength with
    | some length => decide (index + 1 = length)
    | none => false
  mayComponent := fun root entity component =>
    match root, component with
    | .component e name _, some wanted => decide (e = entity && name = wanted)
    | .component e _ _, none => decide (e = entity)
    | _, _ => false

/-- A conservative answer never rules out an actually equal/reachable case. -/
structure Conservative (a : Alias) : Prop where
  root : ∀ x y, a.mayRoot x y = true → x = y
  operand : ∀ x y, a.mayOperand x y = true → x = y
  keyName : ∀ x y, a.mayKeyName x y = true → x = y
  entity : ∀ x y, a.mayEntity x y = true → x = y
  reach : ∀ index origin, a.mayReach index origin = true → origin ≤ index
  last : ∀ oldLength index, a.mayLast oldLength index = true →
    ∃ length, oldLength = some length ∧ index + 1 = length
  component : ∀ root entity component, a.mayComponent root entity component = true →
    ∃ name stamp, (component = none ∨ component = some name) ∧
      Root.component entity name stamp = root

/-- `Refines broad exact`: every exact hit is also a broad hit. -/
def Refines (broad exact : Alias) : Prop :=
  (∀ x y, exact.mayRoot x y = true → broad.mayRoot x y = true) ∧
  (∀ x y, exact.mayOperand x y = true → broad.mayOperand x y = true) ∧
  (∀ x y, exact.mayKeyName x y = true → broad.mayKeyName x y = true) ∧
  (∀ x y, exact.mayEntity x y = true → broad.mayEntity x y = true) ∧
  (∀ x y, exact.mayReach x y = true → broad.mayReach x y = true) ∧
  (∀ n i, exact.mayLast n i = true → broad.mayLast n i = true) ∧
  (∀ r e c, exact.mayComponent r e c = true → broad.mayComponent r e c = true)

/-- The empty, maximally-conservative alias (unknown means possibly equal). -/
def unknownAlias : Alias where
  mayRoot := fun _ _ => true
  mayOperand := fun _ _ => true
  mayKeyName := fun _ _ => true
  mayEntity := fun _ _ => true
  mayReach := fun _ _ => true
  mayLast := fun _ _ => true
  mayComponent := fun _ _ _ => true

/-! ## Edit kill sets (`kill.rs:180-364`) -/

def Position.here (p : Position) : List Pattern := p.path.map Pattern.is

def Place.position (p : Place) : Position := ⟨p.root, p.path.map Prod.fst⟩

def extend (path : List Pattern) (step : Pattern) : List Pattern := path ++ [step]

/-- Container-common value, ancestor-value and length areas (`kill.rs:201-208`). -/
def valuesAndLen (here : List Pattern) : List Area :=
  [ ⟨here, .subtree, ⟨false, false, false, true⟩⟩,
    ⟨here, .ancestors, ⟨false, false, false, true⟩⟩,
    ⟨here, .exact, ⟨false, true, false, false⟩⟩ ]

/- Structural layout equality used by the cycle guard (no BEq instance needed). -/
mutual
  def layoutEq : Layout → Layout → Bool
    | .scalar, .scalar => true
    | .record a, .record b => fieldsEq a b
    | .sum a, .sum b => fieldsEq a b
    | .array a, .array b => layoutEq a b
    | .fixedArray a n, .fixedArray b m => decide (n = m) && layoutEq a b
    | .map a, .map b => layoutEq a b
    | .registryMap a, .registryMap b => layoutEq a b
    | _, _ => false

  def fieldsEq : List (String × Layout) → List (String × Layout) → Bool
    | [], [] => true
    | (a, x) :: xs, (b, y) :: ys => decide (a = b) && layoutEq x y && fieldsEq xs ys
    | _, _ => false
end

/-- K(q,T): record recursion, sum branch renewal and container members
(`kill.rs:210-262`). Structural size bounds recursion; the visited guard
handles cyclic hand-written layouts conservatively. -/
def renewed : Nat → List Layout → List Pattern → Layout → List Area
  | 0, _, here, _ => [⟨here, .subtree, Facts.all⟩]
  | fuel + 1, seen, here, layout =>
    match layout with
    | .scalar => []
    | .record fields =>
        if seen.any (fun old => layoutEq old layout) then
          [⟨here, .subtree, Facts.all⟩]
        else
          fields.flatMap fun (name, ty) =>
            renewed fuel (layout :: seen) (extend here (.is (.field name))) ty
    | .sum _ =>
        [ ⟨extend here .anyCase, .subtree, Facts.shape⟩,
          ⟨here, .exact, ⟨false, false, true, false⟩⟩ ]
    | .array _ | .fixedArray _ _ | .map _ | .registryMap _ =>
        [ ⟨extend here .anyMember, .subtree, Facts.shape⟩,
          ⟨here, .exact, ⟨false, true, false, false⟩⟩ ]

def itemLayout : Layout → Option Layout
  | .map item | .registryMap item => some item
  | _ => none

def emptyKillSet : KillSet :=
  ⟨false, none, [], [], [], false, none⟩

def atAreas (set : KillSet) (p : Place) (areas : List Area) : KillSet :=
  { set with root := some p.root, areas := areas }

/-- The kill set of an edit. `everything` deliberately ignores its `next` world. -/
def kills : Edit → KillSet
  | .nothing => emptyKillSet
  | .everything _ => { emptyKillSet with everything := true }
  | .store p layout _ =>
      let here := p.position.here
      atAreas emptyKillSet p
        ([ ⟨here, .subtree, ⟨false, false, false, true⟩⟩,
           ⟨here, .ancestors, ⟨false, false, false, true⟩⟩ ] ++ renewed (layoutSize layout) [] here layout)
  | .push p _ _ =>
      atAreas emptyKillSet p (valuesAndLen p.position.here)
  | .pop p oldLength =>
      atAreas { emptyKillSet with popLength := some oldLength } p
        (valuesAndLen p.position.here ++
          [⟨extend p.position.here .last, .subtree, ⟨true, false, false, false⟩⟩])
  | .insert p index _ _ | .erase p index =>
      atAreas emptyKillSet p
        (valuesAndLen p.position.here ++
          [⟨extend p.position.here (.fromIndex index), .subtree, ⟨true, false, false, false⟩⟩])
  | .sort p | .clear p =>
      atAreas emptyKillSet p
        (valuesAndLen p.position.here ++
          [⟨extend p.position.here .anyMember, .subtree, ⟨true, false, false, false⟩⟩])
  | .put p key layout _ =>
      let here := p.position.here
      let more := match itemLayout layout with
        | none => []
        | some item => renewed (layoutSize item) [] (extend here (.is (.key key))) item
      atAreas emptyKillSet p (valuesAndLen here ++ more)
  | .putRegistry p key layout _ =>
      let here := p.position.here
      let more := match itemLayout layout with
        | none => []
        | some item => renewed (layoutSize item) [] (extend here (.is (.registryKey key))) item
      atAreas emptyKillSet p (valuesAndLen here ++ more)
  | .remove p key =>
      atAreas emptyKillSet p
        (valuesAndLen p.position.here ++
          [⟨extend p.position.here (.is (.key key)), .subtree, ⟨true, false, false, false⟩⟩])
  | .removeRegistry p key =>
      atAreas emptyKillSet p
        (valuesAndLen p.position.here ++
          [⟨extend p.position.here (.is (.registryKey key)), .subtree, ⟨true, false, false, false⟩⟩])
  | .takeLocal _ p =>
      atAreas emptyKillSet p [⟨p.position.here, .subtree, Facts.all⟩]
  | .attach entity name _ _ | .detach entity name =>
      { emptyKillSet with components := [(entity, some name)] }
  | .destroy entity =>
      { emptyKillSet with components := [(entity, none)], alive := [entity] }
  | .spawn => { emptyKillSet with notAlive := true }

/-! ## Area matching and hit testing (`kill.rs:367-441`) -/

/-- One projection match. `Last` uses the edit's pre-pop length metadata. -/
def matchesPattern (set : KillSet) (alias : Alias) : Pattern → Step → Bool
  | .is (.field a), .field b => decide (a = b)
  | .is (.case a), .case b => decide (a = b)
  | .is (.index a), .index b => alias.mayOperand a b
  | .is (.key a), .key b => alias.mayOperand a b
  | .is (.registryKey a), .registryKey b => alias.mayKeyName a b
  | .anyCase, .case _ => true
  | .anyMember, .index _ | .anyMember, .key _ | .anyMember, .registryKey _ => true
  | .fromIndex origin, .index index => alias.mayReach index origin
  | .last, .index index => alias.mayLast set.popLength index
  | _, _ => false

def matchesFrom (set : KillSet) (alias : Alias) : List Pattern → List Step → Nat → Bool
  | [], _, _ => true
  | _ :: _, [], _ => false
  | pattern :: patterns, step :: steps, index =>
      matchesPattern set alias pattern step && matchesFrom set alias patterns steps (index + 1)

/-- Exact/subtree/ancestor coverage (`kill.rs:401-412`). -/
def covers (set : KillSet) (alias : Alias) (area : Area) (path : List Step) : Bool :=
  let compared := match area.reach with
    | .exact => area.path.length
    | .subtree => area.path.length
    | .ancestors => path.length
  let fits := match area.reach with
    | .exact => decide (path.length = area.path.length)
    | .subtree => decide (area.path.length ≤ path.length)
    | .ancestors => decide (path.length < area.path.length)
  fits && matchesFrom set alias (area.path.take compared) (path.take compared) 0

/-- Test one fact against a kill set (`KillSet::hits`, kill.rs:369-399). -/
def hits (set : KillSet) (alias : Alias) : Fact → Bool
  | .at kind position =>
      if set.everything then true else
      let localHit := set.root.elim false fun root =>
        alias.mayRoot root position.root && set.areas.any fun area =>
          area.facts.has kind && covers set alias area (position.path.map Prod.fst)
      localHit || set.components.any fun (entity, component) =>
        alias.mayComponent position.root entity component
  | .installed entity name =>
      if set.everything then true else
      set.components.any fun (other, which) =>
        alias.mayEntity other entity && which.elim true (fun wanted => decide (wanted = name))
  | .alive entity =>
      if set.everything then true else set.alive.any fun other => alias.mayEntity other entity
  | .notAlive _ => if set.everything then true else set.notAlive

/-- Kill test for an arbitrary alias analysis. -/
def killedWith (alias : Alias) (edit : Edit) (fact : Fact) : Bool := hits (kills edit) alias fact

/-- Kill test for exact aliases (`kill.rs` concrete analysis instance). -/
def killed (edit : Edit) (fact : Fact) : Bool := killedWith exactAlias edit fact

/-! ## Conservative monotonicity -/

theorem matchesPattern_refines {broad exact : Alias} (h : Refines broad exact)
    (set : KillSet) (pattern : Pattern) (step : Step)
    (hit : matchesPattern set exact pattern step = true) :
    matchesPattern set broad pattern step = true := by
  obtain ⟨hr, ho, hk, he, hreach, hlast, hcomponent⟩ := h
  cases pattern with
  | is ps =>
      cases ps <;> cases step <;> simp only [matchesPattern] at hit ⊢ <;>
        first
        | exact hit
        | exact ho _ _ hit
        | exact hk _ _ hit
        | exact hreach _ _ hit
        | exact hlast _ _ hit
  | anyCase =>
      cases step <;> simp only [matchesPattern] at hit ⊢ <;> exact hit
  | anyMember =>
      cases step <;> simp only [matchesPattern] at hit ⊢ <;> exact hit
  | fromIndex origin =>
      cases step <;> simp only [matchesPattern] at hit ⊢ <;>
        first
        | exact hit
        | exact hreach _ _ hit
  | last =>
      cases step <;> simp only [matchesPattern] at hit ⊢ <;>
        first
        | exact hit
        | exact hlast _ _ hit

theorem matchesFrom_refines {broad exact : Alias} (h : Refines broad exact)
    (set : KillSet) : ∀ patterns steps index,
      matchesFrom set exact patterns steps index = true →
      matchesFrom set broad patterns steps index = true := by
  intro patterns
  induction patterns with
  | nil => simp [matchesFrom]
  | cons pattern patterns ih =>
      intro steps index hit
      cases steps with
      | nil => simp [matchesFrom] at hit
      | cons step steps =>
          simp only [matchesFrom, Bool.and_eq_true_iff] at hit ⊢
          exact ⟨matchesPattern_refines h set pattern step hit.1,
            ih steps (index + 1) hit.2⟩

theorem covers_refines {broad exact : Alias} (h : Refines broad exact)
    (set : KillSet) (area : Area) (path : List Step)
    (hit : covers set exact area path = true) : covers set broad area path = true := by
  cases hcase : area.reach <;>
    simp only [covers, hcase, Bool.and_eq_true_iff] at hit ⊢
  all_goals
    exact ⟨hit.1, matchesFrom_refines h set _ _ _ hit.2⟩

theorem hits_refines {broad exact : Alias} (h : Refines broad exact)
    (set : KillSet) (fact : Fact) (hit : hits set exact fact = true) :
    hits set broad fact = true := by
  have href := h
  obtain ⟨hr, ho, hk, he, hreach, hlast, hcomponent⟩ := h
  by_cases everything : set.everything = true
  · cases fact <;> simp [hits, everything]
  · cases fact with
    | «at» kind position =>
        simp only [hits, everything, Bool.false_eq_true, ↓reduceIte, Bool.or_eq_true_iff] at hit ⊢
        rcases hit with localHit | component
        · cases hroot : set.root with
          | none => simp [hroot] at localHit
          | some root =>
              simp only [hroot, Option.elim_some, Bool.and_eq_true_iff] at localHit ⊢
              refine Or.inl ⟨hr _ _ localHit.1, ?_⟩
              rcases List.any_eq_true.mp localHit.2 with ⟨area, areaMem, areaHit⟩
              exact List.any_eq_true.mpr ⟨area, areaMem, by
                simp only [Bool.and_eq_true_iff] at areaHit ⊢
                exact ⟨areaHit.1, covers_refines href set area (position.path.map Prod.fst) areaHit.2⟩⟩
        · rcases List.any_eq_true.mp component with ⟨⟨entity, which⟩, entryMem, componentHit⟩
          exact Or.inr (List.any_eq_true.mpr ⟨(entity, which), entryMem,
            hcomponent _ _ _ componentHit⟩)
    | installed entity name =>
        simp only [hits, everything, Bool.false_eq_true, ↓reduceIte, Bool.and_eq_true_iff] at hit ⊢
        rcases List.any_eq_true.mp hit with ⟨⟨other, which⟩, entryMem, entryHit⟩
        exact List.any_eq_true.mpr ⟨(other, which), entryMem, by
          simp only [Bool.and_eq_true_iff] at entryHit ⊢
          exact ⟨he _ _ entryHit.1, entryHit.2⟩⟩
    | alive entity =>
        simp only [hits, everything, Bool.false_eq_true, ↓reduceIte] at hit ⊢
        rcases List.any_eq_true.mp hit with ⟨other, otherMem, entityHit⟩
        exact List.any_eq_true.mpr ⟨other, otherMem, he _ _ entityHit⟩
    | notAlive entity =>
        simpa [hits, everything] using hit

/-- Exact kills are included in every conservative refinement. -/
theorem killedWith_mono {broad exact : Alias} (h : Refines broad exact)
    (edit : Edit) (fact : Fact) (hit : killedWith exact edit fact = true) :
    killedWith broad edit fact = true :=
  hits_refines h (kills edit) fact hit

theorem killed_le_unknown (edit : Edit) (fact : Fact) (hit : killed edit fact = true) :
    killedWith unknownAlias edit fact = true := by
  apply killedWith_mono (broad := unknownAlias) (exact := exactAlias) _ edit fact hit
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩ <;> intros <;> rfl

end

end Faux.Mid
