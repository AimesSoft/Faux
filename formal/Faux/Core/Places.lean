import Faux.Core.Link

namespace Faux.Core
open Lean

inductive Root where
  | resource (id : Id) | slot (index : Nat) | component (entity : Nat) (id : Id) (install : Nat)
  deriving BEq, ToJson, FromJson, Inhabited
inductive Part where
  | field (name : String) | index (key : Nat) | inside
  deriving BEq, ToJson, FromJson, Inhabited
structure Place where
  root : Root
  path : List Part := []
  witnesses : List (List Part × Nat) := []
  deriving BEq, ToJson, FromJson, Inhabited
abbrev Table (key val : Type) := List (key × val)
def put [BEq κ] (pairs : Table κ α) (key : κ) (v : α) := (key,v) :: pairs.filter (·.1 != key)
structure Heap where
  resources : Table Id Json := []
  cells : Table Nat Json := []
  entities : List Nat := []
  components : Table (Nat × Id) (Nat × Json) := []
  edits : Table Root (List (List Part × Nat)) := []
  serial : Nat := 1
  deriving Inhabited

def Heap.rootValue (h : Heap) : Root → Option Json
  | .resource id => h.resources.lookup id | .slot i => h.cells.lookup i
  | .component ent id stamp => do
    let (actual,v) ← h.components.lookup (ent,id)
    guard (actual == stamp); return v

def project (v : Json) : Part → Option Json
  | .field k => (v.getObjVal? k).toOption
  | .index i => (v.getArrVal? i).toOption
  | .inside => (v.getObjVal? "some").toOption

def Heap.generation (h : Heap) (root : Root) (path : List Part) :=
  (((h.edits.lookup root).getD []).filter (fun (zone,_) => zone.length < path.length && zone.isPrefixOf path)).foldl (fun stamp edit => max stamp edit.2) 0

def Heap.resolve (h : Heap) (place : Place) : Option Json := do
  guard (place.witnesses.all fun (path,stamp) => h.generation place.root path == stamp)
  place.path.foldlM project (← h.rootValue place.root)

def Heap.extend (h : Heap) (base : Place) (part : Part) : Check Place := do
  let parent ← need (h.resolve base) "stale parent position"
  let _ ← need (project parent part) "absent position"
  let path := base.path ++ [part]
  let witnesses := match part with | .field _ => base.witnesses | _ => (path,h.generation base.root path)::base.witnesses
  return {base with path,witnesses}

def replaceAt (v replacement : Json) : List Part → Check Json
  | [] => return replacement
  | part::rest => do
    let child ← need (project v part) "absent position"
    let changed ← replaceAt child replacement rest
    match part with
    | .field k => return v.setObjVal! k changed
    | .inside => return v.setObjVal! "some" changed
    | .index i => return .arr ((← v.getArr?).setIfInBounds i changed)

def Heap.store (h : Heap) (place : Place) (value : Json) : Check Heap := do
  let _ ← need (h.resolve place) "stale position"
  let full ← replaceAt (← need (h.rootValue place.root) "stale root") value place.path
  let clock := put ((h.edits.lookup place.root).getD []) place.path h.serial
  let h := {h with serial := h.serial+1, edits := put h.edits place.root clock}
  return match place.root with
    | .slot i => {h with cells := put h.cells i full}
    | .resource id => {h with resources := put h.resources id full}
    | .component ent id stamp => {h with components := put h.components (ent,id) (stamp,full)}

def overlaps (a b : Place) := a.root == b.root && (a.path.isPrefixOf b.path || b.path.isPrefixOf a.path)

end Faux.Core
