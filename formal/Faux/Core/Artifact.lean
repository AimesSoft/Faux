import Lean.Data.Json

namespace Faux.Core
open Lean

/-! 格式 1 的线协议。

身份 `Id` 有两种写法：具名 `{"pkg":…,"name":…}` 和派生 `{"derived":{"owner":…,"node":…}}`
（匿名函数提升后的声明）。类型多出 `const`（类型层常量）、`assoc`（关联类型投影）和
`fn`（函数类型）。声明的 `generics` 每项可以是字符串（无约束类型形参），也可以是
`{name,kind:"type",bounds:[…]}` 或 `{name,kind:"const",ty}`。`uses` 的 `wrap` 带
`downstreamCounts` 区间 `{min,max}`。规范见 `lang/核心形.md`。 -/

structure Id where
  pkg : String
  name : String
  /-- 派生身份链：从最内层算起，每一项是「父节点的身份里的键」。具名身份为空。
  链的意义是纠错用的显示名与规范里的身份相等性；具名身份就是 `{pkg,name}`。 -/
  derived : List String := []
  deriving Repr, Inhabited, DecidableEq

/-- 派生身份：`owner` 的节点 `node` 提升出来的匿名函数。 -/
structure DerivedId where
  owner : Id
  node : String
  deriving BEq, Repr, Inhabited

namespace Id

/-- 身份相等只看整条派生链；由 `DecidableEq` 定义，律证明是平凡的。 -/
instance : BEq Id := ⟨fun left right => decide (left = right)⟩

instance : LawfulBEq Id where
  rfl := by intro a; simp [BEq.beq]
  eq_of_beq := by intro a b h; simpa [BEq.beq] using of_decide_eq_true h

def named (pkg name : String) : Id := ⟨pkg,name,[]⟩

/-- 派生身份复用具名部分，`node` 记在身份链里。 -/
def ofDerived (derived : DerivedId) : Id :=
  ⟨derived.owner.pkg,derived.owner.name,derived.owner.derived ++ [derived.node]⟩

def label (id : Id) := id.pkg ++ "::" ++ id.name

/-- 派生身份的父层身份（去掉最内一层的节点键）。 -/
def parent (id : Id) : Id := ⟨id.pkg,id.name,id.derived.dropLast⟩

private def quote (text : String) : String := "\"" ++ text ++ "\""

private partial def nameJson (id : Id) : String :=
  match id.derived with
  | [] => "{\"pkg\":" ++ quote id.pkg ++ ",\"name\":" ++ quote id.name ++ "}"
  | _ => "{\"derived\":{\"owner\":" ++ nameJson (parent id) ++ ",\"node\":" ++ quote (id.derived.getLast!) ++ "}}"

/-- Rust 参考机打印函数名用的写法：具名身份是名字，派生身份是 `#derived{…}`。 -/
def displayName (id : Id) : String :=
  match id.derived.reverse with
  | [] => id.name
  | node :: _ => "#derived{\"owner\":" ++ nameJson (parent id) ++ ",\"node\":\"" ++ node ++ "\"}"

end Id

private partial def idJson (id : Id) : Json :=
  match id.derived with
  | [] => Json.mkObj [("pkg",toJson id.pkg),("name",toJson id.name)]
  | _ => Json.mkObj [("derived",Json.mkObj [("owner",idJson (Id.parent id)),("node",toJson (id.derived.getLast!))])]
private def derivedJson (derived : DerivedId) : Json :=
  Json.mkObj [("derived",Json.mkObj [("owner",idJson derived.owner),("node",toJson derived.node)])]

private partial def readIdRaw : Nat → Json → Except String Id
  | 0, _ => throw "identity nesting"
  | fuel+1, value => do
    let obj ← value.getObj?
    if obj.contains "derived" then
      let inner ← value.getObjVal? "derived"
      let node ← inner.getObjValAs? String "node"
      let owner ← readIdRaw fuel (← inner.getObjVal? "owner")
      return Id.ofDerived ⟨owner,node⟩
    return ⟨← value.getObjValAs? String "pkg",← value.getObjValAs? String "name",[]⟩

instance : ToJson Id := ⟨idJson⟩
instance : ToJson DerivedId := ⟨derivedJson⟩
instance : FromJson Id := ⟨fun value => readIdRaw (value.compress.length+1) value⟩
instance : FromJson DerivedId := ⟨fun value => do
  let inner ← value.getObjVal? "derived"
  return ⟨← fromJson? (α := Id) (← inner.getObjVal? "owner"),← inner.getObjValAs? String "node"⟩⟩

structure Anchor where
  decl : Id
  key : String
  deriving BEq, Repr, ToJson, FromJson, Inhabited

/-- 锚点相等：`==` 成立即相等（`Anchor` 的 `BEq` 是逐字段比较）。

编解码往返由 `Main.lean` 在装载时对整份制品动态检查（`roundtrips`）：
身份嵌套深度随燃料变化，不可能在类型层面给出对所有深度的定义等式。 -/
theorem Anchor.eq_of_beq {left right : Anchor} (same : (left == right) = true) : left = right := by
  obtain ⟨decl,key⟩ := left
  obtain ⟨otherDecl,otherKey⟩ := right
  have split : (decl == otherDecl && key == otherKey) = true := same
  simp only [Bool.and_eq_true] at split
  obtain ⟨sameDecl,sameKey⟩ := split
  have declEq : decl = otherDecl := by simpa [BEq.beq] using of_decide_eq_true sameDecl
  have keyEq : key = otherKey := by simpa using of_decide_eq_true sameKey
  subst declEq; subst keyEq; rfl

inductive Mode where
  | val | ref | inout | own
  deriving BEq, Repr, ToJson, FromJson, Inhabited, DecidableEq

/-- 类型层常量的值：十进制数，或浮点的位型 `{"bits":…}`。 -/
inductive ConstValue where
  | num (mantissa : Int) (exponent : Nat)
  | bits (pattern : Nat)
  deriving BEq, Repr, DecidableEq, Inhabited

namespace ConstValue

def encode : ConstValue → Json
  | .num mantissa exponent => .num ⟨mantissa,exponent⟩
  | .bits pattern => Json.mkObj [("bits",Json.num ⟨Int.ofNat pattern,0⟩)]

def ofJson (value : Json) : Except String ConstValue := do
  if let .ok pattern := value.getObjValAs? Nat "bits" then return .bits pattern
  let number ← value.getNum?
  return .num number.mantissa number.exponent

end ConstValue

structure ArgSlot (α : Type) where
  key : String
  ty : α
  mode : Mode
  deriving BEq, Repr, ToJson, Inhabited

inductive Ty where
  | prim (name : String) | var (name : String) | named (id : Id)
  | app (head arg : Ty)
  | args (slots : List (ArgSlot Ty))
  | const (ty : Ty) (value : ConstValue)
  | assoc (source : Ty) (iface : Id) (name : String)
  | fn (params : List (Ty × Mode)) (result : Ty) (escaping : Bool)
  deriving BEq, Repr, Inhabited

/-- 编码用显式预算递归，避免为嵌套列表写结构递归的尺寸论证。 -/
def Ty.encodeFuel : Nat → Ty → Json
  | 0, _ => .null
  | fuel+1, ty => match ty with
    | .prim name => Json.mkObj [("prim",Json.mkObj [("name",Json.str name)])]
    | .var name => Json.mkObj [("var",Json.mkObj [("name",Json.str name)])]
    | .named id => Json.mkObj [("named",Json.mkObj [("id",Lean.toJson id)])]
    | .app head arg => Json.mkObj [("app",Json.mkObj [("head",head.encodeFuel fuel),("arg",arg.encodeFuel fuel)])]
    | .args slots => Json.mkObj [("args",Json.mkObj [("slots",Json.arr (slots.toArray.map fun slot =>
        Json.mkObj [("key",Json.str slot.key),("ty",slot.ty.encodeFuel fuel),("mode",Lean.toJson slot.mode)]))])]
    | .const inner value => Json.mkObj [("const",Json.mkObj [("ty",inner.encodeFuel fuel),("v",value.encode)])]
    | .assoc source iface name => Json.mkObj [("assoc",Json.mkObj [("of",source.encodeFuel fuel),
        ("iface",Lean.toJson iface),("name",Json.str name)])]
    | .fn params result escaping => Json.mkObj [("fn",Json.mkObj [("params",Json.arr (params.toArray.map fun param =>
        Json.mkObj [("ty",param.1.encodeFuel fuel),("mode",Lean.toJson param.2)])),
        ("result",result.encodeFuel fuel),("escaping",Json.bool escaping)])]

/-- 类型嵌套深度的上限。制品里的类型远达不到这个深度；超出的部分编成 `null`，
往返检查会把它当成不一致报出来，而不是悄悄通过。 -/
def typeDepth : Nat := 1000

def Ty.encode (ty : Ty) : Json := ty.encodeFuel typeDepth

instance : ToJson Ty := ⟨Ty.encode⟩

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
        return ⟨← slot.getObjValAs? String "key", ← readTy fuel (← slot.getObjVal? "ty"),
          ← slot.getObjValAs? Mode "mode"⟩)
    if let .ok obj := j.getObjVal? "var" then return .var (← obj.getObjValAs? String "name")
    if let .ok obj := j.getObjVal? "named" then return .named (← obj.getObjValAs? Id "id")
    if let .ok obj := j.getObjVal? "const" then
      return .const (← readTy fuel (← obj.getObjVal? "ty")) (← ConstValue.ofJson (← obj.getObjVal? "v"))
    if let .ok obj := j.getObjVal? "assoc" then
      return .assoc (← readTy fuel (← obj.getObjVal? "of")) (← obj.getObjValAs? Id "iface")
        (← obj.getObjValAs? String "name")
    if let .ok obj := j.getObjVal? "fn" then
      let params ← obj.getObjValAs? (List Json) "params"
      let slots ← params.mapM fun param => do
        return (← readTy fuel (← param.getObjVal? "ty"),← param.getObjValAs? Mode "mode")
      return .fn slots (← readTy fuel (← obj.getObjVal? "result")) (← obj.getObjValAs? Bool "escaping")
    let obj ← j.getObjVal? "app"
    return .app (← readTy fuel (← obj.getObjVal? "head")) (← readTy fuel (← obj.getObjVal? "arg"))

instance (priority := high) : FromJson Ty := ⟨fun j => readTy (j.compress.length+1) j⟩


mutual
  def Ty.decEqual (left right : Ty) : Decidable (left = right) := by
    cases left <;> cases right <;>
      simp only [reduceCtorEq, Ty.prim.injEq, Ty.var.injEq, Ty.named.injEq, Ty.app.injEq, Ty.args.injEq,
        Ty.const.injEq, Ty.assoc.injEq, Ty.fn.injEq] <;>
      first
        | infer_instance
        | apply Ty.slotsDecEqual
        | apply Ty.paramsDecEqual
        | exact @instDecidableAnd _ _ (Ty.decEqual _ _) (Ty.decEqual _ _)
        | exact @instDecidableAnd _ _ (Ty.decEqual _ _) inferInstance
        | exact @instDecidableAnd _ _ (Ty.decEqual _ _) (@instDecidableAnd _ _ inferInstance inferInstance)
        | exact @instDecidableAnd _ _ (Ty.paramsDecEqual _ _) (@instDecidableAnd _ _ (Ty.decEqual _ _) inferInstance)
  termination_by sizeOf left
  decreasing_by all_goals simp_wf <;> omega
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
            let _ := String.decEq key name
            let _ : DecidableEq Mode := inferInstance
            let _ := Ty.slotsDecEqual tail rest
            simp only [List.cons.injEq, ArgSlot.mk.injEq]
            infer_instance
  termination_by sizeOf left
  decreasing_by all_goals simp_wf <;> omega
  def Ty.paramsDecEqual (left right : List (Ty × Mode)) : Decidable (left = right) := by
    cases left with
    | nil => cases right <;> simp only [reduceCtorEq] <;> infer_instance
    | cons param tail =>
      cases right with
      | nil => exact isFalse (by simp)
      | cons other rest =>
        cases param with | mk ty mode =>
          cases other with | mk arg passing =>
            let _ := Ty.decEqual ty arg
            let _ : DecidableEq Mode := inferInstance
            let _ := Ty.paramsDecEqual tail rest
            simp only [List.cons.injEq, Prod.mk.injEq]
            infer_instance
  termination_by sizeOf left
  decreasing_by all_goals simp_wf <;> omega
end

instance : DecidableEq Ty := Ty.decEqual

/-- 类型里是否含类型变量。含变量的类型在声明层面不能选出具体实现。 -/
def Ty.hasVarFuel (fuel : Nat) (ty : Ty) : Bool :=
  match fuel with
  | 0 => false
  | fuel+1 => match ty with
    | .var _ => true
    | .app head arg => head.hasVarFuel fuel || arg.hasVarFuel fuel
    | .args slots => slots.any fun slot => slot.ty.hasVarFuel fuel
    | .assoc source _ _ => source.hasVarFuel fuel
    | .fn params result _ => params.any (fun param => param.1.hasVarFuel fuel) || result.hasVarFuel fuel
    | _ => false

/-- 类型嵌套深度的上限，与编码预算一致。 -/
def typeBudget : Nat := 1000

def Ty.hasVar (ty : Ty) : Bool := Ty.hasVarFuel typeBudget ty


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

instance : DecidableEq Slot := fun left right => by
  cases left with | mk k1 t1 m1 d1 => cases right with | mk k2 t2 m2 d2 =>
    have _ := Ty.decEqual t1 t2
    have _ := String.decEq k1 k2
    have _ : DecidableEq Mode := inferInstance
    have _ : DecidableEq (Option String) := inferInstance
    simp only [Slot.mk.injEq]
    infer_instance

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
  | constant | registry | stage | system | entry | generator | interface | impl
  deriving BEq, Repr, ToJson, FromJson, Inhabited

/-- 声明的类型形参：无约束、带接口约束、或常量形参。 -/
inductive Generic where
  | type (name : String) (bounds : List Id := [])
  | const (name : String) (ty : Ty)
  deriving BEq, Repr, Inhabited

namespace Generic

def name : Generic → String
  | .type name _ => name
  | .const name _ => name

def bounds : Generic → List Id
  | .type _ bounds => bounds
  | .const _ _ => []

def toJson : Generic → Json
  | .type name bounds => if bounds.isEmpty then Json.mkObj [("name",Json.str name)]
      else Json.mkObj [("name",Json.str name),("kind",Json.str "type"),("bounds",Lean.toJson bounds)]
  | .const name ty => Json.mkObj [("name",Json.str name),("kind",Json.str "const"),
      ("ty",ty.encode)]

end Generic

instance : ToJson Generic := ⟨Generic.toJson⟩
instance : FromJson Generic := ⟨fun value => do
  if let .ok name := value.getStr? then return .type name []
  let name ← value.getObjValAs? String "name"
  let kind ← match value.getObjVal? "kind" with
    | .ok found => found.getStr?
    | .error _ => pure "type"
  if kind == "const" then return .const name (← value.getObjValAs? Ty "ty")
  let bounds ← if let .ok items := value.getObjValAs? (List Json) "bounds" then
      items.mapM (fromJson? (α := Id)) else pure []
  return .type name bounds⟩

inductive Origin where
  | receiver | arg (index : Nat) | defaultValue
  deriving BEq, Repr, ToJson, FromJson, Inhabited

/-- 调用计划的静态目标：声明，或接口方法（装载时按实现选择）。 -/
inductive PlanTarget where
  | decl (id : Id)
  | method (iface : Id) (name : String) (selfTy : Ty)
  deriving BEq, Repr, Inhabited

/-- 直接声明目标（而非接口方法）。 -/
def PlanTarget.isDecl : PlanTarget → Bool
  | .decl _ => true
  | .method _ _ _ => false

def PlanTarget.toJson : PlanTarget → Json
  | .decl id => Lean.toJson id
  | .method iface name selfTy => Json.mkObj [("method",Json.mkObj [("iface",Lean.toJson iface),
      ("name",Json.str name),("self",selfTy.encode)])]

instance : ToJson PlanTarget := ⟨PlanTarget.toJson⟩
instance : FromJson PlanTarget := ⟨fun value => do
  if let .ok method := value.getObjVal? "method" then
    return .method (← method.getObjValAs? Id "iface") (← method.getObjValAs? String "name") (← method.getObjValAs? Ty "self")
  return .decl (← fromJson? (α := Id) value)⟩

structure Plan where
  target : PlanTarget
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
  | load | store | insert | insertKey | construct (form : String) (names : List String)
  | binary (name : String) | convert | lift | arguments (plan : Plan) | apply (plan : Plan)
  | makeFn (target : Id) | callFn
  | branch | matchOn (patterns : List Pattern) | miss | loop | block
  | bind (slot : Slot) | alias (slot : Slot) | ret | brk (depth : Nat) | cont (depth : Nat)
  | yield | emit | events (eventType : Id) | inputs | constant (id : Id) | registryGet (id : Id)
  | constParam (name : String)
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
  ty : Ty := .prim "unit"
  initial : Option Initial := none
  fallback : Option String := none
  fallbackTree : Option VariantFallback := none
  /-- 接口成员带方法签名；数据成员为 `none`。 -/
  api : Option Interface := none
  deriving BEq, Inhabited

/-- 缺省字段按 `none`/空表读入；Rust 侧对缺省项不写键。 -/
private def optionalField (value : Json) (key : String) : Option Json :=
  match value.getObjVal? key with
  | .ok (.null) => none
  | .ok found => some found
  | .error _ => none

/-- 编码时省略缺省项，与 Rust 的 `skip_serializing_if` 保持一致。 -/
private def omitWhen (condition : Bool) (key : String) (value : Json)
    (fields : List (String × Json)) : List (String × Json) :=
  if condition then fields else (key,value) :: fields

private def memberJson : Member → Json
  | ⟨name,ty,initial,fallback,fallbackTree,api⟩ =>
    let fields : List (String × Json) := [("name",Json.str name)]
    let fields := omitWhen (ty == .prim "unit") "ty" (toJson ty) fields
    let fields := omitWhen initial.isNone "initial" (toJson initial) fields
    let fields := omitWhen fallback.isNone "fallback" (Lean.toJson fallback) fields
    let fields := omitWhen fallbackTree.isNone "fallbackTree" (toJson fallbackTree) fields
    let fields := omitWhen api.isNone "api" (toJson api) fields
    Json.mkObj fields

instance : ToJson Member := ⟨memberJson⟩

private def readOptional (α : Type) [FromJson α] (value : Json) (key : String) : Except String (Option α) :=
  match optionalField value key with
  | none => pure none
  | some found => return some (← fromJson? (α := α) found)

private def readOr (α : Type) [FromJson α] (value : Json) (key : String) (fallback : α) : Except String α :=
  match optionalField value key with
  | none => pure fallback
  | some found => fromJson? (α := α) found

private def readMember (value : Json) : Except String Member := do
  let name ← value.getObjValAs? String "name"
  let api ← readOptional Interface value "api"
  let ty ← readOr Ty value "ty" (.prim "unit")
  let initial ← readOptional Initial value "initial"
  let fallback ← readOptional String value "fallback"
  let fallbackTree ← readOptional VariantFallback value "fallbackTree"
  return ⟨name,ty,initial,fallback,fallbackTree,api⟩

instance (priority := high) : FromJson Member := ⟨readMember⟩

/-- `impl` 项：接口、实现者类型、关联类型和方法表。 -/
structure Implementation where
  iface : Id
  forTy : Ty
  assoc : List (String × Ty) := []
  methods : List (String × Id) := []
  deriving BEq, Repr, Inhabited

private def implementationJson (impl : Implementation) : Json :=
  Json.mkObj [("iface",toJson impl.iface),("for",toJson impl.forTy),
    ("assoc",Json.mkObj (impl.assoc.map fun (k,v) => (k,toJson v))),
    ("methods",Json.mkObj (impl.methods.map fun (k,v) => (k,toJson v)))]

instance : ToJson Implementation := ⟨implementationJson⟩
instance : FromJson Implementation := ⟨fun value => do
  let assoc ← (← value.getObjValAs? (Std.TreeMap String Json) "assoc").toList.mapM fun (k,v) => do
    return (k,← fromJson? (α := Ty) v)
  let methods ← (← value.getObjValAs? (Std.TreeMap String Json) "methods").toList.mapM fun (k,v) => do
    return (k,← fromJson? (α := Id) v)
  return ⟨← value.getObjValAs? Id "iface",← value.getObjValAs? Ty "for",assoc,methods⟩⟩

structure Decl where
  id : Id
  kind : Kind
  generics : List Generic := []
  api : Interface := {}
  members : List Member := []
  assoc : List String := []
  impl : Option Implementation := none
  initial : Option Initial := none
  body : Option Body := none
  defaultNodes : List Node := []
  effects : Effects := {}
  stage : Option Id := none
  after : List Id := []
  nosuspend : Bool := false
  deriving BEq, Inhabited

private def declJson (decl : Decl) : Json :=
  let ⟨id,kind,generics,api,members,assoc,impl,initial,body,defaultNodes,effects,stage,after,nosuspend⟩ := decl
  let fields : List (String × Json) :=
    [("id",toJson id),("kind",toJson kind),("generics",toJson generics),("api",toJson api),
     ("members",toJson members),("effects",toJson effects),("after",toJson after),("nosuspend",toJson nosuspend)]
  let fields := omitWhen assoc.isEmpty "assoc" (toJson assoc) fields
  let fields := omitWhen impl.isNone "impl" (toJson impl) fields
  let fields := omitWhen initial.isNone "initial" (toJson initial) fields
  let fields := omitWhen body.isNone "body" (toJson body) fields
  let fields := omitWhen defaultNodes.isEmpty "defaultNodes" (toJson defaultNodes) fields
  let fields := omitWhen stage.isNone "stage" (toJson stage) fields
  Json.mkObj fields

instance : ToJson Decl := ⟨declJson⟩

private def readDecl (value : Json) : Except String Decl := do
  let id ← value.getObjValAs? Id "id"
  let kind ← value.getObjValAs? Kind "kind"
  let generics ← readOr (List Generic) value "generics" []
  let api ← readOr Interface value "api" {}
  let members ← readOr (List Member) value "members" []
  let assoc ← readOr (List String) value "assoc" []
  let impl ← readOptional Implementation value "impl"
  let initial ← readOptional Initial value "initial"
  let body ← readOptional Body value "body"
  let defaultNodes ← readOr (List Node) value "defaultNodes" []
  let effects ← readOr Effects value "effects" {}
  let stage ← readOptional Id value "stage"
  let after ← readOr (List Id) value "after" []
  let nosuspend ← readOr Bool value "nosuspend" false
  return ⟨id,kind,generics,api,members,assoc,impl,initial,body,defaultNodes,effects,stage,after,nosuspend⟩

instance (priority := high) : FromJson Decl := ⟨readDecl⟩

/-- 下游次数区间：`min` 是任何正常完成路径至少进入几次，`max` 是至多几次。 -/
structure DownstreamCounts where
  min : Nat
  max : Option Nat
  deriving BEq, Repr, Inhabited

/-- 旧制品的裸数组写法按无上界读入。 -/
def DownstreamCounts.legacy (_counts : List Nat) : DownstreamCounts := ⟨0,none⟩

private def downstreamJson (counts : DownstreamCounts) : Json :=
  Json.mkObj [("min",toJson counts.min),("max",toJson counts.max)]

private def readDownstream (value : Json) : Except String DownstreamCounts := do
  if let .ok min := value.getObjValAs? Nat "min" then
    let max ← if let .ok .null := value.getObjVal? "max" then pure none
      else pure (some (← value.getObjValAs? Nat "max"))
    return ⟨min,max⟩
  return .legacy (← fromJson? (α := List Nat) value)

inductive Usage where
  | call | wrap (downstreamCounts : DownstreamCounts) | fields | construct | copy | compare | cases | wildcard
  deriving BEq, Repr, Inhabited

def Usage.toJson : Usage → Json
  | .call => "call" | .fields => "fields" | .construct => "construct" | .copy => "copy"
  | .compare => "compare" | .cases => "cases" | .wildcard => "wildcard"
  | .wrap counts => Json.mkObj [("wrap",Json.mkObj [("downstreamCounts",downstreamJson counts)])]

instance : ToJson Usage := ⟨Usage.toJson⟩
instance : FromJson Usage := ⟨fun value => do
  if let .ok name := value.getStr? then
    match name with
    | "call" => return .call | "fields" => return .fields | "construct" => return .construct
    | "copy" => return .copy | "compare" => return .compare | "cases" => return .cases
    | "wildcard" => return .wildcard
    | _ => throw ("unknown use " ++ name)
  let wrap ← value.getObjVal? "wrap"
  return .wrap (← readDownstream (← wrap.getObjVal? "downstreamCounts"))⟩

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

/-- 往返检查：解码再编码后再解码，两次解码必须得到同一制品。
Rust 侧对缺省字段不写键，所以不能拿原 JSON 的字节或键集比较。 -/
def roundtrips (text : String) : Except String Bool := do
  let first ← decode text
  let again ← decode (encode first)
  return again == first

structure Woven where
  original : Option Node
  layers : List Patch
  deriving Inhabited

end Faux.Core
