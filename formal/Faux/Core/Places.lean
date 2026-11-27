import Faux.Core.Link

namespace Faux.Core
open Lean

inductive Root where
  | resource (id : Id) | slot (index : Nat) | component (entity : Nat) (id : Id) (install : Nat)
  deriving BEq, ToJson, FromJson, Inhabited
inductive Part where
  | field (name : String) | index (key : Nat) | entry (key : Json) | inside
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
  installs : Table (Root × List Part) Nat := []
  serial : Nat := 1
  nextEntity : Nat := 1
  deriving Inhabited

def Heap.rootValue (h : Heap) : Root → Option Json
  | .resource id => h.resources.lookup id | .slot i => h.cells.lookup i
  | .component ent id stamp => do
    let (actual,v) ← h.components.lookup (ent,id)
    guard (actual == stamp); return v

def project (v : Json) : Part → Option Json
  | .field k => (v.getObjVal? k).toOption
  | .index i => (v.getArrVal? i).toOption
  | .entry key => (fromJson? (α := List (Json × Json)) v).toOption >>= List.lookup key
  | .inside => (v.getObjVal? "some").toOption

def Heap.generation (h : Heap) (root : Root) (path : List Part) :=
  (((h.edits.lookup root).getD []).filter (fun (zone,_) => zone.length < path.length && zone.isPrefixOf path)).foldl (fun stamp edit => max stamp edit.2) ((h.installs.lookup (root,path)).getD 0)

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
    | .entry key =>
      let entries ← fromJson? (α := List (Json × Json)) v
      return toJson (entries.map fun (k,old) => (k,if k == key then changed else old))

def Heap.writeAt (h : Heap) (place : Place) (value : Json) (zones : List (List Part)) : Check Heap := do
  let _ ← need (h.resolve place) "stale position"
  let full ← replaceAt (← need (h.rootValue place.root) "stale root") value place.path
  let clock := zones.foldl (fun clocks zone => put clocks zone h.serial) ((h.edits.lookup place.root).getD [])
  let h := {h with serial := h.serial+1, edits := put h.edits place.root clock}
  return match place.root with
    | .slot i => {h with cells := put h.cells i full}
    | .resource id => {h with resources := put h.resources id full}
    | .component ent id stamp => {h with components := put h.components (ent,id) (stamp,full)}

def replacedZones (ds : List Decl) : Nat → Ty → Json → Json → List Part → Check (List (List Part))
  | 0, _, _, _, _ => throw "赋值结构深度超过值的大小"
  | fuel+1, ty, old, fresh, path => do
    match ty with
    | .named id =>
      let decl ← lookup ds id
      if decl.kind == .variant then
        if (← old.getObjVal? "tag") != (← fresh.getObjVal? "tag") then return [path]
        return []
      let groups ← decl.members.mapM fun member => do
        replacedZones ds fuel member.ty (← old.getObjVal? member.name) (← fresh.getObjVal? member.name) (path ++ [.field member.name])
      return groups.flatten
    | .app (.prim "optional") element =>
      if old == .null || fresh == .null then return if old == fresh then [] else [path]
      replacedZones ds fuel element (← old.getObjVal? "some") (← fresh.getObjVal? "some") (path ++ [.inside])
    | .app (.prim "array") _ | .app (.app (.prim "map") _) _ | .app (.app (.prim "orderedMap") _) _ => return [path]
    | _ => return []

def Heap.store (h : Heap) (ds : List Decl) (ty : Ty) (place : Place) (value : Json) : Check Heap := do
  let old ← need (h.resolve place) "stale position"
  h.writeAt place value (← replacedZones ds (old.compress.length+1) ty old value place.path)

def Heap.installKey (h : Heap) (base : Place) (key : Json) : Heap :=
  {h with serial := h.serial+1, installs := put h.installs (base.root,base.path ++ [.entry key]) h.serial}

def overlaps (a b : Place) := a.root == b.root && (a.path.isPrefixOf b.path || b.path.isPrefixOf a.path) &&
  a.witnesses.all (fun (path,stamp) => (b.witnesses.lookup path).all (· == stamp))

end Faux.Core
