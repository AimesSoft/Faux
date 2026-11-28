import Front.Resolve

namespace Front
open Faux.Core

namespace ImportCollector

private structure Context where
  modules : List Module
  artifact : Artifact
  declarations : List Decl
  pos : Pos := ⟨1, 1⟩
  allowed : Effects

private abbrev Collect := StateT (List Import) (Except Issue)

private def problem (ctx : Context) (message : String) : Collect α :=
  throw ⟨ctx.pos, "emit-import", message⟩

private def signature (ctx : Context) (target : Faux.Core.Id) :=
  (ctx.modules.findSome? fun mod => mod.decls.find? (·.identity == target))

private def payloadType : List Ty → Ty
  | [] => .prim "unit" | [one] => one | many => many.foldl Ty.app (.prim "tuple")

private def parts : Ty → Option (List Ty)
  | .prim "tuple" => some []
  | .app head arg => (parts head).map (· ++ [arg])
  | _ => none

private def memberType (ctx : Context) (target : Faux.Core.Id) (name : String) : Collect Ty := do
  let fromMembers := fun (members : List Member) => (members.find? (·.name == name)).map Member.ty
  if let some ty := ctx.artifact.extensions.findSome? (fun ext =>
      if ext.target == target then fromMembers ext.members else none) then return ty
  if let some decl := ctx.artifact.decls.find? (·.id == target) then
    if let some ty := fromMembers decl.members then return ty
  if let some decl := signature ctx target then
    if let some (_,ty) := decl.fields.find? (·.1.text == name) then return ty
    if let some (_,tys) := (decl.variants ++ decl.addedVariants).find? (·.1.text == name) then
      return payloadType tys
  for mod in ctx.modules do
    for ext in mod.extensions do
      if (mod.lookup ext.target.text).any (·.identity == target) then
        for member in ext.members do
          match member with
          | .field key ty _ => if key.text == name then return mod.resolveType ty
          | .variant key payload _ => if key.text == name then return payloadType (payload.map (mod.resolveType ∘ Prod.snd))
  problem ctx s!"找不到成员 {target.pkg}.{target.name}.{name}"

private def recordUse (ctx : Context) (target : Faux.Core.Id) (uses : List Usage := [])
    (names params : List String := []) (window : Option (String × Interface) := none) : Collect Unit := do
  if target.pkg == ctx.artifact.pkg then return
  let some decl := ctx.declarations.find? (·.id == target) | problem ctx s!"找不到导入声明 {target.pkg}.{target.name}"
  let result := if [Kind.record,.uniqueRecord,.component,.resource,.variant].contains decl.kind then .named target else decl.api.result
  let slots := decl.api.params.filterMap fun param =>
    if params.contains param.key then some {param with defaultRoot := none} else none
  unless params.all (fun key => slots.any (·.key == key)) do problem ctx s!"{target.name} 的调用槽不存在"
  let members ← names.mapM fun name => do return ({name, ty := ← memberType ctx target name} : Member)
  let item : Import := {
    target, kind := decl.kind, anchor := window.map Prod.fst
    api := (window.map Prod.snd).getD {params := slots, result}, members, uses
    domain := ctx.artifact.domain, allowed := ctx.allowed}
  let same := fun (old : Import) => old.target == target && old.anchor == item.anchor && old.allowed == item.allowed
  let compatible := fun (old : Import) => same old &&
    (old.api == item.api || (window.isNone && (old.uses.isEmpty || uses.isEmpty))) &&
    (!(old.uses ++ uses).contains .construct || old.members == members ||
      (old.uses.isEmpty && old.members.isEmpty) || (uses.isEmpty && members.isEmpty))
  if let some old := (← get).find? compatible then
    let merged := {old with
      api := if old.uses.isEmpty then item.api else old.api
      members := (old.members ++ members).eraseDups, uses := (old.uses ++ uses).eraseDups}
    modify (·.map fun previous => if previous == old then merged else previous)
  else modify (item :: ·)

private def typeIds : Ty → List Faux.Core.Id
  | .named target => [target]
  | .app head arg => typeIds head ++ typeIds arg
  | .args slots => slots.flatMap fun slot => typeIds slot.ty
  | _ => []
termination_by ty => sizeOf ty
decreasing_by
  all_goals simp_wf
  all_goals first | omega | (rename_i member; have := List.sizeOf_lt_of_mem member; cases slot; simp_all <;> omega)

private def scanType (ctx : Context) (ty : Ty) : Collect Unit :=
  (typeIds ty).forM fun target => recordUse ctx target

private def scanApi (ctx : Context) (api : Interface) : Collect Unit := do
  scanType ctx api.result
  for slot in api.params ++ api.captures do scanType ctx slot.ty

private def scanInitialFuel (ctx : Context) : Nat → Ty → Lean.Json → Collect Unit
| 0, _, _ => problem ctx "初值遍历燃料耗尽"
| fuel+1, ty, value => do
  let recur := scanInitialFuel ctx fuel
  match ty with
  | .named target =>
    let variant := (signature ctx target).any (·.kind == .variant) ||
      ctx.artifact.decls.any (fun decl => decl.id == target && decl.kind == .variant)
    if variant then
      let .ok name := value.getObjValAs? String "tag" | problem ctx "枚举初值缺少变体名"
      recordUse ctx target [.construct] [name]
      let payload ← memberType ctx target name
      let .ok args := value.getObjValAs? (List Lean.Json) "args" | problem ctx "枚举初值缺少负载"
      match args with
      | [one] => recur payload one
      | many => for (arg,argTy) in many.zip ((parts payload).getD []) do recur argTy arg
    else
      let .ok fields := value.getObj? | problem ctx "结构初值需要字段表"
      recordUse ctx target [.construct] (fields.toList.map Prod.fst)
      for (name,field) in fields.toList do recur (← memberType ctx target name) field
  | .app (.prim "optional") elem =>
    if let .ok child := value.getObjVal? "some" then recur elem child
  | .app (.prim "array") elem | .app (.prim "set") elem | .app (.app (.prim "fixedArray") elem) _ =>
    if let .arr items := value then for child in items do recur elem child
  | .app (.app (.prim "map") key) elem | .app (.app (.prim "orderedMap") key) elem =>
    if let .arr items := value then for row in items do
      if let .arr pair := row then
        if let some first := pair[0]? then recur key first
        if let some second := pair[1]? then recur elem second
  | _ =>
    if let some types := parts ty then
      if let .arr items := value then for (child,expected) in items.toList.zip types do recur expected child

private def scanInitial (ctx : Context) (ty : Ty) (value : Lean.Json) : Collect Unit :=
  scanInitialFuel ctx (value.compress.length + 1) ty value

private def scanPatternFuel (ctx : Context) : Nat → Pattern → Ty → Collect Unit
| 0, _, _ => problem ctx "模式遍历燃料耗尽"
| fuel+1, pat, ty => do
  let recur := scanPatternFuel ctx fuel
  match pat, ty with
  | .tag name items, .named target =>
    recordUse ctx target [.cases] [name]
    let payload ← memberType ctx target name
    let types := if items.length == 1 then [payload] else (parts payload).getD []
    unless items.length == types.length do problem ctx "变体模式负载不符"
    for (child,expected) in items.zip types do recur child expected
  | .tuple items, _ =>
    for (child,expected) in items.zip ((parts ty).getD []) do recur child expected
  | .any, .named target | .bind _, .named target =>
    if (signature ctx target).any (·.kind == .variant) then recordUse ctx target [.cases,.wildcard]
  | _, _ => pure ()

private def scanPattern (ctx : Context) (pat : Pattern) (ty : Ty) : Collect Unit :=
  scanPatternFuel ctx ((Lean.toJson pat).compress.length + 1) pat ty

private def scanNodes (base : Context) (nodes : List Node) : Collect Unit := do
  let index := Std.TreeMap.ofList (nodes.map fun node => (node.key,node)) compare
  for node in nodes do
    let ctx := {base with pos := ⟨node.site.line,node.site.column⟩}
    scanType ctx node.ty
    let children ← node.edges.mapM fun edge => match index.get? edge.child with
      | some child => pure child | none => problem ctx s!"找不到子节点 {edge.child}"
    match node.op with
    | .arguments plan | .apply plan | .start plan | .schedule plan =>
      for ty in plan.types do scanType ctx ty
      let keys := plan.slots.filterMap fun (key,origin) => if origin == .defaultValue then none else some key
      recordUse ctx plan.target [.call] [] keys
    | .field name =>
      if let some (.named target) := children.head?.map Node.ty then recordUse ctx target [.fields] [name]
    | .construct "record" names | .construct "variant" names =>
      if let .named target := node.ty then recordUse ctx target [.construct] names
    | .local _ | .load =>
      if let .named target := node.ty then
        if (signature ctx target).any (·.kind == .record) then recordUse ctx target [.copy]
    | .binary op =>
      if ["==","!=","eq","ne"].contains op then
        if let some child := children.head? then
          for target in typeIds child.ty do recordUse ctx target [.compare]
    | .matchOn patterns =>
      if let some subject := children.head? then for pat in patterns do scanPattern ctx pat subject.ty
    | .conditions checks =>
      for (check,child) in checks.zip children do
        match check with
        | .probe slot => scanType ctx slot.ty
        | .present pat => if let .app (.prim "optional") elem := child.ty then scanPattern ctx pat elem
        | .test => pure ()
    | .bind slot | .alias slot => scanType ctx slot.ty
    | .advanceRow _ slots => for slot in slots do scanType ctx slot.ty
    | .resource target | .component target | .events target | .constant target | .registryGet target
    | .install target | .remove target | .entryId target _ | .register target _ | .registerValue target
    | .openCursor (.registry target) | .openCursor (.inputs target) => recordUse ctx target
    | .query targets => for target in targets do recordUse ctx target
    | .openCursor (.rows terms _) => for (target,_) in terms do recordUse ctx target
    | _ => pure ()

private def scanMember (ctx : Context) (target : Faux.Core.Id) (member : Member) : Collect Unit := do
  scanType ctx member.ty
  if let some init := member.initial then scanInitial ctx member.ty init.value
  if let some tree := member.fallbackTree then
    for slot in tree.payload.filterMap id do scanType ctx slot.ty
    scanNodes ctx tree.body.nodes
  else if let some name := member.fallback then recordUse ctx target [.construct] [name]

private def aroundCounts (body : Body) : Option (List Nat) := do
  if !body.nodes.any (fun node => match node.op with | .next _ => true | _ => false) then return [0]
  let sum := fun (left right : List Nat) => (left.flatMap fun a => right.map (a + ·)).eraseDups
  let index := Std.TreeMap.ofList (body.nodes.map fun node => (node.key,node)) compare
  let rec counts : Nat → String → Option (List Nat)
    | 0, _ => none
    | fuel+1, key => do
      let node ← index.get? key
      let kids ← node.edges.mapM fun edge => counts fuel edge.child
      match node.op, kids with
      | .branch, [test,yes,no] => return sum test (yes ++ no)
      | .matchOn _, subject :: arms => return sum subject arms.dropLast.flatten
      | .ret, [result] => if key == body.root then some result else none
      | .loop, _ | .conditions _, _ | .advanceRow .., _ | .withScope _, _ | .deferScope _, _ => none
      | .next _, _ => return kids.foldl sum [1]
      | _, _ => return kids.foldl sum [0]
  return (← counts body.nodes.length body.root).eraseDups.mergeSort

private def collect (ctx : Context) : Collect Unit := do
  for decl in ctx.artifact.decls do
    let src := signature ctx decl.id
    let pureWorld := [Kind.entry,.generator,.constant].contains decl.kind || src.any (·.pureSource)
    let sync := decl.nosuspend || (decl.kind == .system && ctx.artifact.domain == .view) ||
      [Kind.entry,.generator,.constant].contains decl.kind
    let here := {ctx with pos := (src.map (·.name.pos)).getD ctx.pos, allowed :=
      ⟨ctx.allowed.read && !pureWorld, ctx.allowed.write && !pureWorld, !sync⟩}
    scanApi here decl.api
    if let some init := decl.initial then scanInitial here decl.api.result init.value
    for target in decl.stage.toList ++ decl.after do recordUse here target
    for member in decl.members do scanMember here decl.id member
    scanNodes here decl.defaultNodes
    if let some body := decl.body then scanNodes here body.nodes
  for ext in ctx.artifact.extensions do
    recordUse ctx ext.target
    for member in ext.members do scanMember ctx ext.target member
  for patch in ctx.artifact.patches do
    scanApi ctx patch.api
    if patch.target.decl.pkg != ctx.artifact.pkg then
      let counts ← match patch.advice with
        | .around => match patch.body.bind aroundCounts with
          | some counts => pure counts | none => problem ctx "不能确定 around 通知各路径进入下游的次数"
        | .replace => pure [0] | .extraCase _ => pure [0,1] | _ => pure [1]
      recordUse ctx patch.target.decl [.wrap counts] [] [] (some (patch.target.key,patch.api))
    if let some body := patch.body then scanNodes ctx body.nodes

end ImportCollector

def emitImports (modules : List Module) (declarations : List Faux.Core.Decl) (artifact : Faux.Core.Artifact) : Except Issue (List Faux.Core.Import) := do
  let allowed : Effects := ⟨artifact.domain == .sim || artifact.domain == .view, artifact.domain == .sim, true⟩
  let (_,imports) ← (ImportCollector.collect {modules, artifact, declarations, allowed}).run []
  return imports.reverse

end Front
