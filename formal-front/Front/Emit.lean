import Front.EmitDecl
import Front.EmitBody
import Front.EmitImports
import Faux.Core.Link

namespace Front
open Lean Faux.Core

private def sourceIndex (mod : Module) (pos : Pos) : Nat :=
  let starts := mod.decls.map (·.start) ++ mod.extensions.map (·.target.pos) ++ mod.adjustments.map (·.name.pos)
  (starts.filter fun loc => loc.line < pos.line || (loc.line == pos.line && loc.col < pos.col)).length

private def emitExtension (mod : Module) (ext : Front.Extension) : Except Issue Faux.Core.Extension := do
  let some target := mod.lookup ext.target.text | throw ⟨ext.target.pos,"scope","找不到扩展目标"⟩
  let members ← ext.members.mapM fun member => do
    match member with
    | .field field raw initial =>
      let ty := mod.resolveType raw
      let initial ← initial.mapM fun tokens => do
        let value ← initializer target tokens
        return Initial.mk (← literalValue mod target (mod.tokenCount+1) value ty)
      return ({name := field.text,ty,initial} : Member)
    | .variant name params fallback =>
      let some tokens := fallback | throw ⟨name.pos,"fallback","扩展变体缺少回退"⟩
      let types := params.map fun param => mod.resolveType param.2
      let payload := params.map fun (binder,ty) => binder.map fun key => ({key := key.text, ty := mod.resolveType ty} : Slot)
      let (body,_) ← emitValueTree mod target tokens (.named target.identity) (payload.filterMap id)
      let legacy := body.nodes.findSome? fun node => match node.op with
        | .construct "variant" [tag] => if node.key == body.root && node.edges.isEmpty then some tag else none
        | _ => none
      let ty := match types with | [] => Ty.prim "unit" | [one] => one | many => many.foldl Ty.app (.prim "tuple")
      let id := Faux.Core.Id.mk mod.pkg s!"$extend.{sourceIndex mod ext.target.pos}.{name.text}"
      return {name := name.text,ty,fallback := legacy,fallbackTree := some ⟨id,payload,body⟩}
  return ⟨target.identity,members⟩

private def emitEntry (mod : Module) (decl : Signature) (stage : Faux.Core.Id) : Except Issue Decl := do
  let some (registry,key) := decl.entry | throw ⟨decl.start,"scope","登记没有注册表目标"⟩
  let some target := mod.lookup registry.text | throw ⟨registry.pos,"scope","找不到登记所属注册表"⟩
  let some tokens := decl.initial | throw ⟨decl.start,"syntax","登记缺少初值"⟩
  let (value,serial) ← emitValueTree mod decl tokens target.result
  let root : Node := {key := s!"e{serial}",op := .register target.identity key.text,ty := .prim "unit",edges := [⟨value.root,.read⟩],site := ⟨mod.pkg,mod.sourceFile,key.pos.line,key.pos.col⟩}
  return {id := ⟨mod.pkg,s!"$entry{sourceIndex mod decl.start}"⟩,kind := .entry,stage := some stage,body := some ⟨value.nodes ++ [root],root.key⟩}

private def emitPatch (modules : List Module) (mod : Module) (all : List Artifact) (patch : Adjustment) : Except Issue (List Faux.Core.Patch) := do
  let stop := fun {α : Type} (why : String) => (throw ⟨patch.name.pos,"unsupported",why⟩ : Except Issue α)
  let some routine := mod.lookup patch.target.text | stop "找不到补丁目标"
  if let some tokens := patch.condition then
    match ← initializer routine tokens with
    | .atom tok =>
      if tok.text == "false" then return []
      unless tok.text == "true" do stop "格式 1 没有动态补丁启用条件"
    | _ => stop "格式 1 没有动态补丁启用条件"
  unless patch.orders.isEmpty do stop "尚未编码通知先后约束"
  let some host := (all.flatMap (·.decls)).find? (·.id == routine.identity) | stop "找不到宿主制品的声明"
  if patch.matchTarget.isSome then stop "尚未编码匹配选择器"
  let (key,api) ← if let some (selector,index) := patch.callTarget then do
      let some owner := modules.find? (·.decls.any (·.identity == host.id)) | stop "找不到宿主作用域"
      let some callee := owner.lookup selector.text | stop "找不到被选调用的声明"
      let sites := (host.body.toList.flatMap (·.nodes)).filter fun node => match node.op with
        | .apply plan => plan.target == callee.identity
        | _ => false
      let selected := match index,sites with
        | none,[node] => some node | some (number+1),_ => sites[number]? | _,_ => none
      let some node := selected | stop "没有唯一的调用节点"
      let api ← (anchorNodeApi (all.flatMap (·.decls)) node []).mapError fun msg => ⟨selector.pos,"selector",msg⟩
      pure (node.key,api)
    else if let some label := patch.label then do
      if patch.initSlot then
        let roots := (host.body.toList.flatMap (·.nodes)).filterMap fun node => do
          let .bind slot := node.op | none
          let edge ← node.edges.head?
          if slot.key.startsWith (label.text ++ "@") then some (edge.child,slot.ty) else none
        let [(key,ty)] := roots | stop "没有唯一的初值节点"
        pure (key,{result := ty})
      else
        let some node := (host.body.toList.flatMap (·.nodes)).find? (·.key == label.text) | stop "制品里找不到具名的目标节点"
        let api ← (anchorNodeApi (all.flatMap (·.decls)) node []).mapError fun msg => ⟨label.pos,"selector",msg⟩
        pure (label.text,api)
    else pure ("$entry",host.api)
  if !patch.advice.isEmpty then
    unless patch.amounts.isEmpty do stop "尚未编码混合通知的次序"
    return ← patch.advice.zipIdx.mapM fun (notice,index) => do
      unless notice.pattern.isNone do stop "尚未编码通知模式"
      let kind ← match notice.op.text with
        | "around" => pure Faux.Core.Advice.around | "replace" => pure .replace
        | "before" => pure .before | "after" => pure .after | "map" => pure .map | _ => stop "尚未编码此通知种类"
      let result := if ["before","after"].contains notice.op.text then Ty.prim "unit" else api.result
      let slots : List Slot := match kind with
        | .map => [{key := "$result",ty := api.result}]
        | .around | .replace => api.params
        | _ => []
      unless slots.length == notice.binders.length do stop "通知参数与核心形接口不符"
      let anchor := (⟨host.id,key⟩ : Anchor)
      let visible ← (anchorApi (all.flatMap (·.decls)) anchor).mapError fun msg => ⟨notice.op.pos,"selector",msg⟩
      let captures := visible.captures.foldl (fun (seen : List (String × Slot)) slot =>
        let name := "host." ++ ((slot.key.splitOn "@").headD slot.key)
        if (seen.lookup name).isSome then seen else seen ++ [(name,slot)]) []
      let capturesForBody := captures.map fun (name,slot) => (name,{slot with key := "host." ++ slot.key, defaultRoot := none})
      let tree ← emitNoticeBody mod {routine with result, start := notice.op.pos} notice.body
        ((notice.binders.zip slots |>.map fun (name,slot) => (name.text,slot)) ++ capturesForBody)
        (if kind == .around then some api else none)
      let used := tree.nodes.filterMap fun node => match node.op with
        | .local name | .localPos name => some name | _ => none
      let usedCaptures := captures.filterMap fun (_,slot) =>
        if used.contains ("host." ++ slot.key) then some {slot with defaultRoot := none} else none
      let api := {api with captures := usedCaptures}
      let name := if index == 0 then patch.name.text else patch.name.text ++ "@" ++ toString (index+1)
      return {id := ⟨mod.pkg,name⟩,target := ⟨host.id,key⟩,api,advice := kind,body := some tree}
  patch.amounts.zipIdx.mapM fun ((op,tokens),index) => do
    let term ← initializer routine tokens
    let (number,sign) ← match term with
      | .atom tok => pure (tok, (1 : Int))
      | .negative mark (.atom tok) => if mark.text == "-" then pure (tok,-1) else stop "此调整量不是整数常量"
      | _ => stop "尚未编码计算出的调整量"
    unless number.tag == .num do stop "此调整量不是整数字面量"
    let amount ← decimalValue number (sign < 0)
    let advice ← match op.text with
      | "add" => pure (Faux.Core.Advice.add amount) | "scale" => pure (.scale amount)
      | "at_least" => pure (.atLeast amount) | "at_most" => pure (.atMost amount)
      | _ => stop "未知调整操作"
    let name := if index == 0 then patch.name.text else patch.name.text ++ "@" ++ toString (index+1)
    return {id := ⟨mod.pkg,name⟩, target := ⟨host.id,key⟩, api, advice}

def emitArtifacts (modules : List Module) : Except (String × Issue) (List Artifact) := do
  let effects := emittedEffects modules
  let orders := modules.flatMap fun owner => owner.decls.flatMap fun decl => (predecessors owner decl modules).1
  let entryStages := (modules.filter (fun owner => owner.decls.any (·.kind == .entry))).map (fun owner => Faux.Core.Id.mk owner.pkg "$entries") |>.eraseDups
  let mut packages : List Artifact := []
  for mod in modules do
    let localize := fun {α : Type} (result : Except Issue α) => result.mapError (mod.sourceFile,·)
    let extensions ← localize <| mod.extensions.mapM (emitExtension mod)
    let mut decls := []
    let stage := Faux.Core.Id.mk mod.pkg "$entries"
    for decl in mod.decls do
      if decl.kind == .entry then
        unless (packages.flatMap (·.decls) ++ decls).any (·.id == stage) do
          decls := decls ++ [{id := stage,kind := .stage}]
        decls := decls ++ [← localize (emitEntry mod decl stage)]
        continue
      let before := orders.filterMap fun (src,dst) => if dst == decl.identity then some src else none
      let before := before.mergeSort fun left right => left.pkg < right.pkg || (left.pkg == right.pkg && left.name ≤ right.name)
      let before := if decl.kind == .stage then before ++ entryStages else before
      decls := decls ++ [← localize (emitDecl emitTrees mod decl ((effects.lookup decl.identity).getD {}) before)]
    if packages.any (·.pkg == mod.pkg) then
      packages := packages.map fun item => if item.pkg == mod.pkg then {item with decls := item.decls ++ decls,extensions := item.extensions ++ extensions} else item
    else packages := packages ++ [{format := 1,base := "1",pkg := mod.pkg,domain := mod.domain,decls,extensions}]
  packages.mapM fun artifact => do
    let owners := modules.filter (·.pkg == artifact.pkg)
    let patches ← owners.flatMapM fun owner => owner.adjustments.flatMapM fun patch =>
      (emitPatch modules owner packages patch).mapError (owner.sourceFile,·)
    let artifact := {artifact with patches}
    let imports ← (emitImports modules (packages.flatMap (·.decls)) artifact).mapError fun issue =>
      ((modules.find? (·.pkg == artifact.pkg)).map (·.sourceFile) |>.getD artifact.pkg,issue)
    return {artifact with imports}

private def omitField (value : Json) (key : String) (empty : Json) :=
  match value with
  | .obj fields => if fields.get? key == some empty then Json.obj (fields.erase key) else value
  | _ => value

private def mapItems (value : Json) (key : String) (f : Json → Json) : Json :=
  match value.getObjVal? key with
  | .ok (.arr items) => value.setObjVal! key (.arr (items.map f))
  | _ => value

def encodeFile (artifact : Artifact) : Except String String := do
  let dense ← Json.parse (encode artifact)
  let members := fun obj => mapItems obj "members" (fun member => omitField member "fallbackTree" .null)
  let sparse := mapItems (mapItems (mapItems (omitField dense "lineage" .null) "decls" (fun decl =>
    members (omitField decl "defaultNodes" (.arr #[])))) "extensions" members) "imports" members
  let text := sparse.compress
  unless (← decode text) == artifact do throw "制品编码往返不一致"
  return text

end Front
