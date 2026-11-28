import Lean.Data.Json

namespace Faux.Core
open Lean

structure Id where
  pkg : String
  name : String
  deriving BEq, Repr, ToJson, FromJson, Inhabited

structure Anchor where
  decl : Id
  key : String
  deriving BEq, Repr, ToJson, FromJson, Inhabited

theorem id_json_roundtrip (id : Id) : fromJson? (toJson id) = .ok id := by cases id; rfl

theorem anchor_json_roundtrip (anchor : Anchor) : fromJson? (toJson anchor) = .ok anchor := by
  cases anchor with | mk id key => cases id; rfl

inductive Mode where
  | val | ref | inout | own
  deriving BEq, Repr, ToJson, FromJson, Inhabited

structure ArgSlot (α : Type) where
  key : String
  ty : α
  mode : Mode
  deriving BEq, Repr, ToJson, Inhabited

inductive Ty where
  | prim (name : String) | var (name : String) | named (id : Id)
  | app (head arg : Ty)
  | args (slots : List (ArgSlot Ty))
  deriving BEq, Repr, ToJson, Inhabited

deriving instance DecidableEq for Id
deriving instance DecidableEq for Mode
mutual
def Ty.decEqual (left right : Ty) : Decidable (left = right) := by
  cases left <;> cases right <;> simp only [reduceCtorEq, Ty.prim.injEq, Ty.var.injEq, Ty.named.injEq, Ty.app.injEq, Ty.args.injEq] <;> first | infer_instance | apply Ty.slotsDecEqual | exact @instDecidableAnd _ _ (Ty.decEqual _ _) (Ty.decEqual _ _)
termination_by sizeOf left
decreasing_by all_goals simp_wf; all_goals omega
def Ty.slotsDecEqual (left right : List (ArgSlot Ty)) : Decidable (left = right) := by
  cases left with
  | nil => cases right <;> simp only [reduceCtorEq] <;> infer_instance
  | cons slot tail =>
    cases right with
    | nil => exact isFalse (by simp)
    | cons other rest =>
      cases slot with | mk key ty mode =>
        cases other with | mk name arg passing =>
          let _ := Ty.decEqual ty arg
          let _ := Ty.slotsDecEqual tail rest
          simp only [List.cons.injEq, ArgSlot.mk.injEq]
          infer_instance
termination_by sizeOf left
decreasing_by all_goals simp_wf; all_goals omega
end
instance : DecidableEq Ty := Ty.decEqual

private def readTy : Nat → Json → Except String Ty
  | 0, _ => throw "type nesting"
  | fuel+1, j => do
    if let .ok obj := j.getObjVal? "prim" then
      let name ← obj.getObjValAs? String "name"
      if name == "args" then throw "实参包必须列出各项"
      return .prim name
    if let .ok obj := j.getObjVal? "args" then
      let slots ← obj.getObjValAs? (List Json) "slots"
      return .args (← slots.mapM fun slot => do
        return ⟨← slot.getObjValAs? String "key", ← readTy fuel (← slot.getObjVal? "ty"), ← slot.getObjValAs? Mode "mode"⟩)
    if let .ok obj := j.getObjVal? "var" then return .var (← obj.getObjValAs? String "name")
    if let .ok obj := j.getObjVal? "named" then return .named (← obj.getObjValAs? Id "id")
    let obj ← j.getObjVal? "app"
    return .app (← readTy fuel (← obj.getObjVal? "head")) (← readTy fuel (← obj.getObjVal? "arg"))

instance : FromJson Ty := ⟨fun j => readTy (j.compress.length+1) j⟩

inductive Access where
  | value | read | write
  deriving BEq, Repr, ToJson, FromJson, Inhabited
inductive Use where
  | read | forward | probe | consume
  deriving BEq, Repr, ToJson, FromJson, Inhabited
structure Slot where
  key : String
  ty : Ty
  mode : Mode := .val
  defaultRoot : Option String := none
  deriving BEq, Repr, ToJson, FromJson, Inhabited
deriving instance DecidableEq for Slot
structure Interface where
  params : List Slot := []
  result : Ty := .prim "unit"
  captures : List Slot := []
  deriving BEq, Repr, ToJson, FromJson, Inhabited
structure Effects where
  read : Bool := false
  write : Bool := false
  suspend : Bool := false
  deriving BEq, Repr, ToJson, FromJson, Inhabited
inductive Domain where
  | sim | view | gpu | any
  deriving BEq, Repr, ToJson, FromJson, Inhabited
inductive Kind where
  | record | uniqueRecord | variant | component | resource | function | task | action
  | constant | registry | stage | system | entry | generator
  deriving BEq, Repr, ToJson, FromJson, Inhabited
inductive Origin where
  | receiver | arg (index : Nat) | defaultValue
  deriving BEq, Repr, ToJson, FromJson, Inhabited
structure Plan where
  target : Id
  types : List Ty := []
  receiver : Bool := false
  slots : List (String × Origin) := []
  deriving BEq, Repr, ToJson, FromJson, Inhabited
inductive Exit where
  | normal | returned | broken | continued | fault
  deriving BEq, Repr, ToJson, FromJson, Inhabited
inductive Tick where
  | call | next | back | spawn | start
  deriving BEq, Repr, ToJson, FromJson, Inhabited
inductive Pattern where
  | any | bind (slot : String) | tag (name : String) (payload : List Pattern)
  | tuple (items : List Pattern) | literal (value : Json)
  deriving Inhabited

private def patternJson : Pattern → Json
  | .any => "any" | .bind k => Json.mkObj [("bind",Json.mkObj [("slot",k)])]
  | .literal v => Json.mkObj [("literal",Json.mkObj [("value",v)])]
  | .tag k ps => Json.mkObj [("tag",Json.mkObj [("name",k),("payload",toJson (ps.map patternJson))])]
  | .tuple ps => Json.mkObj [("tuple",Json.mkObj [("items",toJson (ps.map patternJson))])]

instance : ToJson Pattern := ⟨patternJson⟩
instance : BEq Pattern := ⟨fun a b => patternJson a == patternJson b⟩

private def readPat : Nat → Json → Except String Pattern
  | 0, _ => throw "pattern nesting"
  | fuel+1, j => do
    if j == toJson "any" then return .any
    if let .ok obj := j.getObjVal? "bind" then return .bind (← obj.getObjValAs? String "slot")
    if let .ok obj := j.getObjVal? "literal" then return .literal (← obj.getObjVal? "value")
    if let .ok obj := j.getObjVal? "tuple" then return .tuple (← (← obj.getObjValAs? (List Json) "items").mapM (readPat fuel))
    let obj ← j.getObjVal? "tag"
    return .tag (← obj.getObjValAs? String "name") (← (← obj.getObjValAs? (List Json) "payload").mapM (readPat fuel))

instance : FromJson Pattern := ⟨fun j => readPat (j.compress.length+1) j⟩
inductive QueryTerm where
  | read | write | optional | without
  deriving BEq, ToJson, FromJson
inductive CursorSource where
  | registry (id : Id) | sequence | inputs (id : Id)
  | rows (terms : List (Id × QueryTerm)) (pairs : Bool)
  deriving BEq, ToJson, FromJson
inductive Condition where
  | test | present (pattern : Pattern) | probe (slot : Slot)
  deriving BEq, ToJson, FromJson
inductive Op where
  | lit (v : Json) | local (slot : String) | localPos (slot : String)
  | field (name : String) | index | component (id : Id) | resource (id : Id) | inside
  | load | store | insert | construct (form : String) (names : List String)
  | binary (name : String) | convert | lift | arguments (plan : Plan) | apply (plan : Plan)
  | branch | matchOn (patterns : List Pattern) | miss | loop | block
  | bind (slot : Slot) | alias (slot : Slot) | ret | brk (depth : Nat) | cont (depth : Nat)
  | yield | emit | events (eventType : Id) | inputs | constant (id : Id) | registryGet (id : Id)
  | start (plan : Plan) | schedule (plan : Plan)
  | spawn | destroy | install (id : Id) | remove (id : Id) | query (required : List Id) | advance
  | openCursor (source : CursorSource) | advanceRow (pattern : Pattern) (slots : List Slot)
  | conditions (checks : List Condition) | snapshot
  | entryId (registry : Id) (key : String) | entryName | registerValue (registry : Id)
  | register (registry : Id) (key : String) | withScope (onExit : List Exit)
  | deferScope (onExit : List Exit) | mark (label : String) | next (replace : List String)
  deriving BEq, ToJson, FromJson, Inhabited
structure Source where
  pkg : String
  file : String
  line : Nat
  column : Nat
  deriving BEq, Repr, ToJson, FromJson, Inhabited
structure Edge where
  child : String
  use : Use := .read
  deriving BEq, Repr, ToJson, FromJson, Inhabited
structure Node where
  key : String
  op : Op
  ty : Ty
  access : Access := .value
  edges : List Edge := []
  site : Source
  tick : Option Tick := none
  deriving BEq, ToJson, FromJson, Inhabited
structure Body where
  nodes : List Node
  root : String
  deriving BEq, ToJson, FromJson, Inhabited
structure Initial where
  value : Json
  deriving BEq, ToJson, FromJson, Inhabited
structure VariantFallback where
  decl : Id
  payload : List (Option Slot)
  body : Body
  deriving BEq, ToJson, FromJson, Inhabited
structure Member where
  name : String
  ty : Ty
  initial : Option Initial := none
  fallback : Option String := none
  fallbackTree : Option VariantFallback := none
  deriving BEq, ToJson, FromJson, Inhabited
private def readMember : Json → Except String Member := fromJson?
instance (priority := high) : FromJson Member where
  fromJson? value := do
    let fields ← value.getObj?
    readMember (if fields.contains "fallbackTree" then value else value.setObjVal! "fallbackTree" .null)
structure Decl where
  id : Id
  kind : Kind
  generics : List String := []
  api : Interface := {}
  members : List Member := []
  initial : Option Initial := none
  body : Option Body := none
  defaultNodes : List Node := []
  effects : Effects := {}
  stage : Option Id := none
  after : List Id := []
  nosuspend : Bool := false
  deriving BEq, ToJson, FromJson, Inhabited
private def readDecl : Json → Except String Decl := fromJson?
instance (priority := high) : FromJson Decl where
  fromJson? value := do
    let fields ← value.getObj?
    readDecl (if fields.contains "defaultNodes" then value else value.setObjVal! "defaultNodes" (.arr #[]))

inductive Usage where
  | call | wrap (downstreamCounts : List Nat) | fields | construct | copy | compare | cases | wildcard
  deriving BEq, ToJson, FromJson, Inhabited
structure Import where
  target : Id
  kind : Kind
  anchor : Option String := none
  api : Interface := {}
  members : List Member := []
  uses : List Usage := []
  domain : Domain
  allowed : Effects
  deriving BEq, ToJson, FromJson, Inhabited
inductive Advice where
  | around | before | after | replace | map | add (n : Json) | scale (n : Json)
  | atLeast (n : Json) | atMost (n : Json) | extraCase (pattern : Pattern)
  deriving BEq, ToJson, FromJson, Inhabited
structure Patch where
  id : Id
  target : Anchor
  api : Interface
  advice : Advice
  body : Option Body := none
  after : List Id := []
  deriving BEq, ToJson, FromJson, Inhabited
structure Extension where
  target : Id
  members : List Member
  deriving BEq, ToJson, FromJson, Inhabited
structure Revision where
  prior : String
  later : String
  declarations : List Id
  anchors : List Anchor
  deriving BEq, FromJson, ToJson, Inhabited

structure Artifact where
  format : Nat
  base : String
  pkg : String
  domain : Domain
  imports : List Import := []
  decls : List Decl := []
  extensions : List Extension := []
  patches : List Patch := []
  lineage : Option (List Revision) := none
  deriving BEq, ToJson, FromJson, Inhabited

mutual
  private def wireJson : Json → String
    | .num number => if number.exponent == 0 then toString number.mantissa else
        toString number.mantissa ++ "e-" ++ toString number.exponent
    | .arr ⟨items⟩ => "[" ++ String.intercalate "," (wireItems items) ++ "]"
    | .obj ⟨⟨tree⟩⟩ => "{" ++ String.intercalate "," (wireFields tree) ++ "}"
    | value => value.compress
  private def wireItems : List Json → List String
    | [] => [] | value :: rest => wireJson value :: wireItems rest
  private def wireFields : Std.DTreeMap.Internal.Impl String (fun _ => Json) → List String
    | .leaf => []
    | .inner _ key value left right => wireFields left ++ (Json.renderString key ++ ":" ++ wireJson value) :: wireFields right
end

def encode (a : Artifact) := wireJson (toJson a)
def decode (s : String) : Except String Artifact := Json.parse s >>= fromJson?

structure Woven where
  original : Option Node
  layers : List Patch
  deriving Inhabited

end Faux.Core
