import Faux.Core.Link

namespace Faux.Core
open Lean

/-- 调用计划的静态目标涉及的声明身份。 -/
def targetId : PlanTarget → Id
  | .decl id => id
  | .method iface _ _ => iface

def Op.refs : Op → List Id
  | .arguments p | .apply p | .start p | .schedule p => [targetId p.target]
  | .resource id | .component id | .events id | .register id _ | .registryGet id | .constant id
  | .install id | .remove id => [id]
  | .query ids => ids
  | .openCursor (.rows terms _) => terms.map Prod.fst
  | .openCursor (.registry id) | .openCursor (.inputs id) | .registerValue id | .entryId id _ => [id]
  | .makeFn id => [id]
  | _ => []

/-- 类型里引用到的声明身份。用显式预算递归，避免为嵌套列表元组写尺寸论证。 -/
def Ty.refsFuel (fuel : Nat) (ty : Ty) : List Id :=
  match fuel with
  | 0 => []
  | fuel+1 => match ty with
    | .named id => [id]
    | .app h a => h.refsFuel fuel ++ a.refsFuel fuel
    | .args slots => slots.flatMap fun slot => slot.ty.refsFuel fuel
    | .assoc source iface _ => source.refsFuel fuel ++ [iface]
    | .fn params result _ => params.flatMap (fun (ty,_) => ty.refsFuel fuel) ++ result.refsFuel fuel
    | _ => []

def Ty.refs (ty : Ty) : List Id := Ty.refsFuel typeBudget ty

def initialValue (ds : List Decl) : Nat → Ty → Json → Check Json
  | 0, _, _ => throw "cyclic default or initial value too deep"
  | fuel+1, ty, v => do
    match ty with
    | .named id =>
      let d ← lookup ds id
      if d.kind == .variant then
        let tag ← v.getObjValAs? String "tag"
        let args ← v.getObjValAs? (List Json) "args"
        let m ← need (d.members.find? (·.name == tag)) "invalid variant"
        if m.ty == unitTy then require args.isEmpty "variant payload"; return v
        let [x] := args | throw "variant payload"
        return Json.mkObj [("tag",toJson tag),("args",toJson [← initialValue ds fuel m.ty x])]
      let obj ← v.getObj?
      require (obj.toList.all fun pair => d.members.any (·.name == pair.1)) "unknown field"
      return Json.mkObj (← d.members.mapM fun m => do
        let val ← need ((v.getObjVal? m.name).toOption.orElse (fun _ => m.initial.map Initial.value)) ("missing field " ++ m.name)
        return (m.name,← initialValue ds fuel m.ty val))
    | .app (.prim "array") t => return toJson (← (← v.getArr?).toList.mapM (initialValue ds fuel t))
    | .app (.app (.prim "fixedArray") t) size =>
      let items ← v.getArr?
      -- 长度是常量（新制 `const` 或旧制 `prim "数字"`）时按它校验项数；
      -- 长度是常量形参时在声明层面取不到值，只能看实际项数。
      if let some length := arrayLength size then
        require (length == items.size) "定长数组项数不符"
      return toJson (← items.toList.mapM (initialValue ds fuel t))
    | .app (.prim "set") t =>
      let items ← (← v.getArr?).toList.mapM (initialValue ds fuel t)
      require (distinct items) "集合初值有重复元素"
      return toJson items
    | .app (.prim "optional") t =>
      if v == .null then return .null
      return Json.mkObj [("some",← initialValue ds fuel t (← v.getObjVal? "some"))]
    | .app (.app (.prim "map") k) t | .app (.app (.prim "orderedMap") k) t =>
      let rows ← fromJson? (α := List (Json × Json)) v
      require (distinct (rows.map Prod.fst)) "duplicate map key"
      return toJson (← rows.mapM fun (key,val) => do return (← initialValue ds fuel k key,← initialValue ds fuel t val))
    | _ =>
      if isNumeric ty then numericLiteral ty v else do require (literalFits ty v) "literal type"; return v

def directEffect : Op → Effects
  | .yield => {suspend := true}
  | .store | .insert | .spawn | .destroy | .install _ | .remove _ | .emit | .start _ | .schedule _ => {write := true}
  | .resource _ | .component _ | .events _ | .inputs | .query _ | .advance
  | .openCursor (.rows ..) | .openCursor (.inputs _) | .snapshot => {read := true}
  | _ => {}
def unionEffect (a b : Effects) : Effects := ⟨a.read || b.read,a.write || b.write,a.suspend || b.suspend⟩
def permits (allowed actual : Effects) := (!actual.read || allowed.read) && (!actual.write || allowed.write) && (!actual.suspend || allowed.suspend)

def closure [BEq α] (edges : List (α × List α)) (seed : List α) : List α :=
  edges.foldl (fun found _ => (found ++ found.flatMap (fun k => (edges.lookup k).getD [])).eraseDups) seed

def bodies (ds : List Decl) (ps : List Patch) : List (Id × List Node) :=
  ds.map (fun d => (d.id,d.defaultNodes ++ (d.body.map Body.nodes).getD [])) ++ ps.map (fun p => (p.id,(p.body.map Body.nodes).getD [])) ++
    (fallbackTrees ds).map (fun (_,tree) => (tree.decl,tree.body.nodes))

private def localWrite (nodes : List Node) : Nat → String → Bool
  | 0, _ => false
  | fuel+1, key => Id.run do
    let some node := nodes.find? (·.key == key) | return false
    match node.op with
    | .localPos key =>
      let binders := nodes.filter fun candidate => match candidate.op with
        | .bind slot | .alias slot => slot.key == key
        | _ => false
      match binders with
      | [{op := .bind _, ..}] => return true
      | [{op := .alias _, edges, ..}] => return edges.head?.any fun edge => localWrite nodes fuel edge.child
      | _ => return false
    | .field _ | .index | .inside => return node.edges.head?.any fun edge => localWrite nodes fuel edge.child
    | _ => return false

def effectsOf (ds : List Decl) (ps : List Patch) : List (Id × Effects) := Id.run do
  let bs := bodies ds ps
  let edges := bs.map fun (id,ns) => (id,ns.filterMap (fun n => match n.op with
      | .apply p | .arguments p => some (targetId p.target) | _ => none) ++
    (ps.filter (·.target.decl == id)).map Patch.id)
  let own := bs.map fun (id,ns) => (id,ns.foldl (fun effects node =>
    let writesLocal := (node.op == .store || node.op == .insert) && node.edges.head?.any (fun edge => localWrite ns ns.length edge.child)
    unionEffect effects (if writesLocal then {} else directEffect node.op)) {})
  return bs.map fun (id,_) => (id,(closure edges [id]).foldl (fun effects key => unionEffect effects ((own.lookup key).getD {})) {})

def checkAdvice (p : Program) (ps : List Patch) : Check Unit := do
  for patch in ps do
    let host ← lookup p.ds patch.target.decl
    let ops := ((patch.body.map Body.nodes).getD []).map Node.op
    if host.kind == .constant then
      require (match patch.advice with | .add _ | .scale _ | .atLeast _ | .atMost _ => true | _ => false) "常量只支持数值调整"
    if (← anchorApi p.ds patch.target).params.any (·.mode == .own) then
      let nexts := ops.filter (fun o => match o with | .next _ => true | _ => false)
      require (nexts.length <= 1 && (nexts.isEmpty || !ops.contains .loop)) "repeated next with ownership"
    match patch.advice with
    | .add raw | .scale raw | .atLeast raw | .atMost raw => require (patch.body.isNone && adjustmentLiteral patch.api.result raw) "调整量与目标类型不符"
    | .extraCase pat =>
      require pat.validNames "模式绑定槽身份不合法"
      let b ← need host.body "分支补丁目标没有函数体"
      let n ← b.get patch.target.key
      let .matchOn old := n.op | throw "case target is not match"
      let subject ← b.get (← need n.edges.head? "匹配缺少对象").child
      let _ ← patternSlots p.ds ((Lean.toJson pat).compress.length+1) pat subject.ty
      require (!old.contains .any && !old.contains pat) "unreachable patch case"
    | .before | .after => require (!ops.contains .ret) "return from before/after"
    | _ => pure ()
    if patch.advice != .around then
      require (!ops.any (fun op => match op with | .next _ => true | _ => false)) "explicit next outside around"

def verify (as : List Artifact) (p : Program) : Check Unit := do
  let ps := as.flatMap Artifact.patches
  checkAdvice p ps
  let effects := effectsOf p.ds ps
  let bs := bodies p.ds ps
  let executableEdges := bs.map fun (id,ns) => (id,ns.filterMap (fun n => match n.op with
    | .apply plan | .start plan | .schedule plan => some (targetId plan.target) | _ => none) ++ (ps.filter (·.target.decl == id)).map Patch.id)
  let dataOnly := bs.filterMap fun (id,ns) => if ns.any (fun n => match n.op with | .register .. | .registerValue _ => true | _ => false) then some id else none
  for a in as do
    let interfaces := a.decls.map Decl.api ++ a.imports.map Import.api ++ a.patches.map Patch.api
    for api in interfaces do
      require ((api.params ++ api.captures).all fun s => plainSlot s.key) "参数或捕获槽身份不合法"
    for (_,tree) in fallbackTrees p.ds do
      require ((tree.payload.filterMap id).all fun s => plainSlot s.key) "回退负载绑定身份不合法"
    let imported := fun (id : Id) => id.pkg == a.pkg || a.imports.any (·.target == id)
    for ext in a.extensions do require (imported ext.target) "extension target not imported"
    for patch in a.patches do
      require (patch.target.decl.pkg == a.pkg || a.imports.any (fun i => i.target == patch.target.decl && i.anchor == some patch.target.key)) "patch anchor not imported"
    let fallbackBodies := a.extensions.flatMap fun ext => ext.members.filterMap fun member =>
      member.fallbackTree.map fun tree => (tree.decl,tree.body.nodes)
    for (id,nodes) in bodies a.decls a.patches ++ fallbackBodies do
      for n in nodes do require ((n.op.refs ++ n.ty.refs).all imported) (id.label ++ "/" ++ n.key ++ ": missing import")
    for (id,_) in fallbackBodies do
      require (permits {} ((effects.lookup id).getD {})) "变体回退必须是纯表达式"
      require (!(closure executableEdges [id]).any dataOnly.contains) "变体回退不能注册数据"
    for d in a.decls do
      let executable := [Kind.function,.task,.action,.system,.generator,.entry].contains d.kind
      require (d.kind == .function || d.body.isSome == executable) ("declaration body: " ++ d.id.label)
      require (distinct (d.api.params.map Slot.key) && distinct (d.members.map Member.name) && distinct d.generics) "duplicate slot/member/type parameter"
      require ((d.api.result.refs ++ d.api.params.flatMap (·.ty.refs) ++ d.members.flatMap (·.ty.refs) ++ d.after ++ d.stage.toList).all imported) "declaration import missing"
      if [.system,.generator,.entry].contains d.kind then require (d.api.params.isEmpty && d.api.result == unitTy) "entry signature"
      let fx := (effects.lookup d.id).getD {}
      if [.system,.task,.action].contains d.kind then require (!(closure executableEdges [d.id]).any dataOnly.contains) "registration after freeze"
      if d.kind == .constant || d.kind == .resource then
        let v ← need d.initial "missing initializer"
        let _ ← initialValue p.ds (p.ds.length + v.value.compress.length + 100) d.api.result v.value
      for m in (← lookup p.ds d.id).members do
        if let some init := m.initial then
          let _ ← initialValue p.ds (p.ds.length + init.value.compress.length + 100) m.ty init.value
      if d.nosuspend then require (!fx.suspend) ("nosuspend: " ++ d.id.label)
      if d.kind == .system && a.domain == .view then require (!fx.suspend) "表现域系统不能让出"
      if [.generator,.entry,.constant].contains d.kind then require (permits {} fx) ("impure data stage: " ++ d.id.label)
      if a.domain != .sim then require (!fx.write && (a.domain == .view || !fx.read)) "domain effect violation"
    for i in a.imports do
      let d ← lookup p.ds i.target
      let fx := (effects.lookup i.target).getD {}
      require (permits i.allowed fx && i.domain == a.domain) ("woven import effect/domain: " ++ i.target.label)
      if i.uses.contains .copy then require (d.kind != .uniqueRecord) "copy unique record"
      if i.uses.contains .construct && d.kind != .variant then require (d.members.all fun m => m.initial.isSome || i.members.any (·.name == m.name)) "missing construction default"
      if i.uses.contains .call then require (d.api.params.all fun s => s.defaultRoot.isSome || i.api.params.any (·.key == s.key)) "missing required parameter"

end Faux.Core
