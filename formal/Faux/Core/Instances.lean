import Faux.Core.Numeric

namespace Faux.Core
open Lean

/-! 接口实现的实例匹配（对应 Rust `compiler/src/instances.rs`）。

接口方法调用在装载时按（接口，具体类型）找唯一实现。实现可以带约束的泛型形参，
也可以在别的实现给出的约束下匹配；匹配失败或不止一个都算装载错误。

递归都用显式预算；预算上限取固定常数，制品里的类型嵌套深度远小于它。 -/

/-- 类型与实例推导的嵌套上限。 -/
def instanceBudget : Nat := 1000

def need (value : Option α) (message : String) : Except String α := value.elim (.error message) .ok

/-- 泛型形参到具体类型的绑定。 -/
abbrev Bindings := List (String × Ty)

/-- 已经证明的约束目标。 -/
abbrev Proof := Id × Ty

def Bindings.instantiateFuel (types : Bindings) : Nat → Ty → Ty
  | 0, _ => .prim "unit"
  | fuel+1, ty => match ty with
    | .var name => (types.lookup name).getD (.var name)
    | .app head arg => .app (instantiateFuel types fuel head) (instantiateFuel types fuel arg)
    | .args slots => .args (slots.map fun slot =>
        ⟨slot.key,instantiateFuel types fuel slot.ty,slot.mode⟩)
    | .assoc source iface name => .assoc (instantiateFuel types fuel source) iface name
    | .fn params result escaping => .fn (params.map fun (ty,mode) => (instantiateFuel types fuel ty,mode))
        (instantiateFuel types fuel result) escaping
    | ty => ty

def Bindings.instantiate (types : Bindings) (ty : Ty) : Ty := types.instantiateFuel instanceBudget ty

/-- 把实现者类型和实际类型对上；已绑定的形参必须一致。 -/
def matchBindFuel (pattern : Ty) (actual : Ty) (into : Bindings) : Nat → Option Bindings
  | 0 => none
  | fuel+1 => match pattern with
    | .var name => match into.lookup name with
      | some bound => if bound == actual then some into else none
      | none => some ((name,actual) :: into)
    | .app head arg => match actual with
      | .app otherHead otherArg => (matchBindFuel head otherHead into fuel).bind fun step => matchBindFuel arg otherArg step fuel
      | _ => none
    | _ => if pattern == actual then some into else none

def matchBind (pattern : Ty) (actual : Ty) (into : Bindings) : Option Bindings :=
  matchBindFuel pattern actual into instanceBudget

/-- 一次实现尝试：规则（泛型形参 + 实现）与实际类型的匹配。 -/
structure Rule where
  id : Id
  generics : List Generic
  impl : Implementation

mutual
  /-- 递归证明一个约束目标成立。 -/
  def proveFuel (iface : Id) (ty : Ty) (assumptions : List Proof) (rules : List Rule)
      (active : List Proof) : Nat → Bool
    | 0 => false
    | fuel+1 =>
      let goal := (iface,ty)
      if assumptions.contains goal then true
      else if active.contains goal then false
      else rules.any fun rule => rule.impl.iface == iface &&
        (matchFuel rule ty assumptions rules (goal :: active) fuel).isSome

  /-- 按一条实现规则匹配实际类型，并检查形参的类型与约束。 -/
  def matchFuel (rule : Rule) (actual : Ty) (assumptions : List Proof) (rules : List Rule)
      (active : List Proof) : Nat → Option Bindings
    | 0 => none
    | fuel+1 => do
      let bound ← matchBind rule.impl.forTy actual []
      let mut result := bound
      for param in rule.generics do
        let value ← result.lookup param.name
        match param, value with
        | .type _ _, .var _ => pure ()
        | .type _ _, .const _ _ => failure
        | .const _ expected, .const inner _ => if expected != inner then failure
        | .const _ _, _ => failure
        | .type _ _, _ => pure ()
        for boundIface in param.bounds do
          unless proveFuel boundIface value assumptions rules active fuel do failure
      return result
end

def prove (iface : Id) (ty : Ty) (assumptions : List Proof) (rules : List Rule) : Bool :=
  proveFuel iface ty assumptions rules [] instanceBudget

def matchWith (rule : Rule) (actual : Ty) (assumptions : List Proof) (rules : List Rule) : Option Bindings :=
  matchFuel rule actual assumptions rules [] instanceBudget

/-- 选唯一匹配的实现；两个或零个都是错误。`assumptions` 让调用方泛型形参上的
约束算作已证明，例如 `T: Ordered` 的实现方法体里可以再调用 `less`。 -/
def selectImpl (rules : List Rule) (iface : Id) (ty : Ty)
    (assumptions : List Proof := []) : Except String (Rule × Bindings) := do
  let candidates := rules.filter (·.impl.iface == iface)
  let matched := candidates.filterMap fun rule => (matchWith rule ty assumptions rules).map (rule,·)
  match matched with
  | [(rule,bindings)] => return (rule,bindings)
  | [] => throw ("不满足接口约束（缺少实现）：" ++ iface.label ++ "，具体类型 " ++
      (if matched.isEmpty then "无候选" else "无匹配"))
  | many => throw ("实现冲突：" ++ iface.label ++ "；匹配实现：" ++
      String.intercalate "、" (many.map fun (rule,_) => rule.id.label))

/-- 把关联类型投影化简到具体类型。 -/
def projectTypeFuel (rules : List Rule) : Nat → Ty → Except String Ty
  | 0, _ => throw "关联类型投影嵌套过深"
  | fuel+1, ty => match ty with
    | .app head arg => return .app (← projectTypeFuel rules fuel head) (← projectTypeFuel rules fuel arg)
    | .args slots => return .args (← slots.mapM fun slot => do
        return ⟨slot.key,← projectTypeFuel rules fuel slot.ty,slot.mode⟩)
    | .fn params result escaping => do
      return .fn (← params.mapM fun (ty,mode) => do return (← projectTypeFuel rules fuel ty,mode))
        (← projectTypeFuel rules fuel result) escaping
    | .assoc source iface name => do
      let owner ← projectTypeFuel rules fuel source
      let (rule,bindings) ← selectImpl rules iface owner
      let item ← need (rule.impl.assoc.lookup name) ("找不到关联类型 `" ++ name ++ "`")
      projectTypeFuel rules fuel (bindings.instantiate item)
    | other => return other

def projectType (rules : List Rule) (ty : Ty) : Except String Ty :=
  projectTypeFuel rules instanceBudget ty

/-- 把类型里的已知约束展开：形式如 `T.Item`，而 `T` 上已知 `T: Head`，
则结果是接口 `Head` 里的同名关联类型。无法展开的投影保留原样。
这是规范里“受约束的类型形参”在声明层面的理解：带变量的类型不选实例，
只把变量上的约束展开成接口声明里的同名关联类型。 -/
def unfoldAssocFuel (assumptions : List Proof) (ifaces : List (Id × List String)) :
    Nat → Ty → Ty
  | 0, ty => ty
  | fuel+1, ty => match ty with
    | .app head arg => .app (unfoldAssocFuel assumptions ifaces fuel head)
        (unfoldAssocFuel assumptions ifaces fuel arg)
    | .args slots => .args (slots.map fun slot =>
        {slot with ty := unfoldAssocFuel assumptions ifaces fuel slot.ty})
    | .fn params result escaping => .fn
        (params.map fun (ty,mode) => (unfoldAssocFuel assumptions ifaces fuel ty,mode))
        (unfoldAssocFuel assumptions ifaces fuel result) escaping
    | .assoc source iface name =>
      .assoc (unfoldAssocFuel assumptions ifaces fuel source) iface name
    | ty => ty

/-- 展开关联类型投影，但展不开时保留原投影（供声明层面比较用）。
`assumptions` 是调用方类型形参上已知的约束。 -/
def projectTypeKeepFuel (rules : List Rule) (assumptions : List Proof) : Nat → Ty → Ty
  | 0, ty => ty
  | fuel+1, ty => match ty with
    | .app head arg => .app (projectTypeKeepFuel rules assumptions fuel head)
        (projectTypeKeepFuel rules assumptions fuel arg)
    | .args slots => .args (slots.map fun slot =>
        {slot with ty := projectTypeKeepFuel rules assumptions fuel slot.ty})
    | .fn params result escaping => .fn
        (params.map fun (ty,mode) => (projectTypeKeepFuel rules assumptions fuel ty,mode))
        (projectTypeKeepFuel rules assumptions fuel result) escaping
    | .assoc source iface name =>
      let owner := projectTypeKeepFuel rules assumptions fuel source
      match selectImpl rules iface owner assumptions with
      | .ok (rule,bindings) =>
        match rule.impl.assoc.lookup name with
        | some item => projectTypeKeepFuel rules assumptions fuel (bindings.instantiate item)
        | none => .assoc owner iface name
      | .error _ => .assoc owner iface name
    | ty => ty

def projectTypeKeep (rules : List Rule) (assumptions : List Proof) (ty : Ty) : Ty :=
  projectTypeKeepFuel rules assumptions instanceBudget ty

def unfoldAssoc (assumptions : List Proof) (ifaces : List Decl) (ty : Ty) : Ty :=
  unfoldAssocFuel assumptions (ifaces.map fun d => (d.id,d.assoc)) instanceBudget ty

end Faux.Core
