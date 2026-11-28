import Faux.Core.RuntimeValue
import Faux.WeaveSugar

namespace Faux.Core
open Lean

structure CaseTest where
  slots : List Slot
  test : Val → Option Env

private def compileTest (ds : List Decl) : Nat → Pattern → Ty → Check (Val → Option Env)
  | 0, _, _ => throw "模式嵌套过深"
  | fuel+1, pat, ty => do
    match pat with
    | .any => return fun _ => some []
    | .bind name => return fun value => some [(name,.val value)]
    | .literal raw =>
      let expected ← decodeVal ds (raw.compress.length+1) ty raw
      return fun value => if value == expected then some [] else none
    | .tuple pats =>
      let types ← need (tupleFields ty) "元组模式类型不符"
      let tests ← (pats.zip types).mapM fun (sub,t) => compileTest ds fuel sub t
      return fun value => do
        let items ← (itemsOf value).toOption
        guard (items.length == tests.length)
        return (← (tests.zip items).mapM fun (test,item) => test item).flatten
    | .tag name pats =>
      let .named id := ty | throw "变体模式类型不符"
      let decl ← lookup ds id
      let member ← need (decl.members.find? (·.name == name)) "找不到模式变体"
      let test : Val → Option Env ← match pats with
        | [] => pure (fun _ => some [])
        | [sub] => compileTest ds fuel sub member.ty
        | _ => compileTest ds fuel (.tuple pats) member.ty
      return fun value => do
        guard ((← (tagOf value).toOption) == name)
        test (view [.arm name] value)

def prepareCase (ds : List Decl) (ty : Ty) (pat : Pattern) : Check CaseTest := do
  let depth := (toJson pat).compress.length+1
  return ⟨← patternSlots ds depth pat ty,← compileTest ds depth pat ty⟩

theorem prepareCase_slots (ready : prepareCase ds ty pat = .ok branch) :
    patternSlots ds ((toJson pat).compress.length+1) pat ty = .ok branch.slots := by
  unfold prepareCase at ready
  cases checked : patternSlots ds ((toJson pat).compress.length+1) pat ty with
  | error message => simp [checked, Bind.bind, Except.bind] at ready
  | ok slots =>
    cases compiled : compileTest ds ((toJson pat).compress.length+1) pat ty with
    | error message => simp [checked, compiled, Bind.bind, Except.bind] at ready
    | ok run =>
      simp [checked, compiled, Bind.bind, Except.bind, pure, Except.pure] at ready
      subst branch
      rfl

theorem prepareCase_bind (ds : List Decl) (ty : Ty) (name : String) :
    prepareCase ds ty (.bind name) = .ok ⟨[⟨name,ty,.val,none⟩], fun value => some [(name,.val value)]⟩ := rfl

structure Loaded extends Program where
  literals : Table Anchor Val := []
  defaults : Table (Id × String) Val := []
  constants : Table Id Val := []
  cases : Table Anchor (List CaseTest) := []
  conditions : Table (Anchor × Nat) CaseTest := []
  extra : Table Id CaseTest := []

def loadInitial (ds : List Decl) (ty : Ty) (raw : Json) : Check Val := do
  let full ← initialValue ds (ds.length+raw.compress.length+100) ty raw
  decodeVal ds (full.compress.length+1) ty full

def modifier (patch : Patch) : Option Faux.Sugar.Modifier := match patch.advice with
  | .add x => some (.add x) | .scale x => some (.scale x)
  | .atLeast x => some (.atLeast x) | .atMost x => some (.atMost x) | _ => none

def adjustValue (modifiers : List Faux.Sugar.Modifier) (ty : Ty) (value : Val) : Check Val := do
  if modifiers.isEmpty then return value
  let number ← intOf value
  let format ← need (intFormat ty) "调整需要整数类型"
  return intVal (← need (Faux.Sugar.modify modifiers number format.lower format.upper) "overflow")

private def adjustConstant (layers : List Patch) (ty : Ty) (value : Val) : Check Val := do
  let adjustments := layers.filterMap fun patch => (modifier patch).map (patch.id, ·)
  match adjustValue (adjustments.map Prod.snd) ty value with
  | .ok result => return result
  | .error message =>
    let rec blame : List (Id × Faux.Sugar.Modifier) → String
      | [] => message
      | (id,_) :: earlier =>
        if (adjustValue (earlier.reverse.map Prod.snd) ty value).isOk then
          "常量调整失败：" ++ id.label ++ "：" ++ message
        else blame earlier
    throw (blame adjustments.reverse)

def prepare (prog : Program) (patches : List Patch) (active : Id → Bool) : Check Loaded := do
  let mut code : Loaded := {toProgram := prog}
  for decl in prog.ds do
    if decl.kind == .constant then
      if let some init := decl.initial then
        let layers := ((prog.regions.lookup ⟨decl.id,"$entry"⟩).map Woven.layers).getD []
        let value ← adjustConstant layers decl.api.result (← loadInitial prog.ds decl.api.result init.value)
        code := {code with constants := (decl.id,value)::code.constants}
    for m in decl.members do
      if let some init := m.initial then
        code := {code with defaults := ((decl.id,m.name),← loadInitial prog.ds m.ty init.value)::code.defaults}
  let bodyTable := bodies prog.ds patches
  for (owner,nodes) in bodyTable.filter (fun (id,_) => active id || (fallbackTrees prog.ds).any (·.2.decl == id)) do
    for node in nodes do
      let anchor := Anchor.mk owner node.key
      match node.op with
      | .lit raw => code := {code with literals := (anchor,← scalarLiteral node.ty raw)::code.literals}
      | .conditions checks =>
        for (condition, index) in checks.zipIdx do
          if let .present pat := condition then
            let edge ← need node.edges[index]? "条件缺少操作数"
            let input ← need (nodes.find? (·.key == edge.child)) "条件操作数不存在"
            let .app (.prim "optional") ty := input.ty | throw "条件操作数不是可选值"
            code := {code with conditions := ((anchor,index),← prepareCase prog.ds ty pat)::code.conditions}
      | .matchOn pats =>
        let edge ← need node.edges.head? "匹配缺少对象"
        let input ← need (nodes.find? (·.key == edge.child)) "找不到匹配对象"
        code := {code with cases := (anchor,← pats.mapM (prepareCase prog.ds input.ty))::code.cases}
        for patch in ((prog.regions.lookup anchor).map Woven.layers).getD [] do
          if let .extraCase pat := patch.advice then
            code := {code with extra := (patch.id,← prepareCase prog.ds input.ty pat)::code.extra}
      | _ => pure ()
  return code

end Faux.Core
