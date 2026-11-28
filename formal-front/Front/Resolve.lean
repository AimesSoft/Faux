import Front.Parse

namespace Front
open Faux.Core

def Signature.identity (decl : Signature) : Faux.Core.Id := ⟨decl.owner, decl.name.text⟩

def Module.lookup (mod : Module) (name : String) : Option Signature :=
  (mod.visible.find? (fun entry => entry.1 == name)).map Prod.snd

def Module.lookupId (mod : Module) (id : Faux.Core.Id) : Option Signature :=
  (mod.visible.find? (fun entry => entry.2.identity == id)).map Prod.snd

private def resolveType (visible : List (String × Signature)) : Ty → Ty
  | .named id => match visible.find? (fun entry => entry.1 == id.name) with
    | some (_, decl) => .named decl.identity
    | none => .named id
  | .app head arg => .app (resolveType visible head) (resolveType visible arg)
  | ty => ty

private def resolveSignature (visible : List (String × Signature)) (decl : Signature) : Signature :=
  { decl with params := decl.params.map (fun param => {param with ty := resolveType visible param.ty})
              result := resolveType visible decl.result
              fields := decl.fields.map (fun (token, ty) => (token, resolveType visible ty))
              variants := decl.variants.map (fun (token, types) => (token, types.map (resolveType visible))) }

def Module.resolveType (mod : Module) (ty : Ty) : Ty := Front.resolveType mod.visible ty

def addMembers (mod : Module) (target : Signature) (members : List ExtensionMember) : Signature :=
  members.foldl (fun decl member => match member with
    | .field name ty init => {decl with
        fields := decl.fields ++ [(name,mod.resolveType ty)]
        fieldDefaults := decl.fieldDefaults ++ (init.toList.map fun tokens => (name.text,tokens))}
    | .variant name payload _ => {decl with addedVariants := decl.addedVariants ++ [(name,payload.map (mod.resolveType ∘ Prod.snd))]}) target

def Module.overlay (mod : Module) (shapes : List Signature) : Module :=
  {mod with visible := mod.visible.map fun (name,decl) => (name,
    (shapes.find? (fun shape => shape.identity == decl.identity)).getD decl)}

def resolveModules (modules : List Module) : List (Module × List Issue) := Id.run do
  let decls := modules.flatMap (·.decls)
  let findPkg := fun name => decls.filter (·.owner == name)
  let hasPkg := fun name => modules.any (·.pkg == name)
  let qualified := fun (decl : Signature) => decl.owner ++ "." ++ decl.name.text
  let expose := fun (alias : String) (decl : Signature) => (alias, decl)
  let ownNames := fun (decl : Signature) => [(decl.name.text, decl), (qualified decl, decl)]
  let mut intermediate := []
  for mod in modules do
    let mut names := (findPkg mod.pkg).flatMap ownNames
    let mut issues := []
    for (token, spec) in mod.imports do
      match spec with
      | .all pkg =>
        if hasPkg pkg then names := names ++ (findPkg pkg).flatMap ownNames
        else issues := ⟨token.pos,"missing-order",s!"找不到模块 `{pkg}`"⟩ :: issues
      | .selected pkg selected =>
        if !hasPkg pkg then issues := ⟨token.pos,"missing-order",s!"找不到模块 `{pkg}`"⟩ :: issues
        else for member in selected do
          if let some decl := (findPkg pkg).find? (·.name.text == member.text) then
            names := names ++ ownNames decl
            if [Kind.record,.uniqueRecord,.component,.resource,.variant].contains decl.kind then
              let methods := (findPkg pkg).filter (fun item => item.kind == .function && item.name.text.startsWith (member.text ++ "."))
              names := names ++ methods.flatMap ownNames
          else issues := ⟨member.pos,"scope",s!"找不到名字 `{pkg}.{member.text}`"⟩ :: issues
      | .path name =>
        if hasPkg name then
          let short := ((name.splitOn ".").reverse.headD name) ++ "."
          names := names ++ (findPkg name).flatMap (fun decl => [(qualified decl,decl), expose (short ++ decl.name.text) decl])
        else if let some decl := decls.find? (fun decl => qualified decl == name) then
          names := names ++ ownNames decl
          if [Kind.record,.uniqueRecord,.component,.resource,.variant].contains decl.kind then
            names := names ++ ((findPkg decl.owner).filter fun item => item.kind == .function && item.name.text.startsWith (decl.name.text ++ ".")).flatMap ownNames
        else issues := ⟨token.pos,"scope",s!"找不到模块或声明 `{name}`"⟩ :: issues
    names := names ++ (findPkg "std.core").flatMap ownNames
    intermediate := ({mod with visible := names, decls := mod.decls.map (resolveSignature names)}, issues.reverse) :: intermediate
  let resolved := intermediate.flatMap (fun entry => entry.1.decls)
  let registryKeys := intermediate.flatMap fun (mod,_) => mod.decls.filterMap fun decl => do
    let (registry,key) ← decl.entry
    let target ← mod.lookup registry.text
    return (target.identity,key.text)
  return intermediate.reverse.map fun (mod, issues) =>
    ({mod with registryKeys, visible := mod.visible.map (fun (name, decl) =>
       (name, (resolved.find? (fun candidate => candidate.identity == decl.identity)).getD decl))}, issues)

private def sameClass (left right : Signature) : Bool :=
  left.kind == right.kind && left.dataStage == right.dataStage

private def predecessors (mod : Module) (decl : Signature) (all : List Module) : List (Faux.Core.Id × Faux.Core.Id) × List Issue := Id.run do
  let mut edges := []
  let mut errors := []
  for order in decl.orders do
    let target := order.target.text
    if decl.kind == .generator then
      let matching := all.flatMap fun item => item.decls.filter fun candidate =>
        candidate.kind == .generator && (candidate.stage.any fun stage =>
          let stageName := (stage.text.splitOn ".").getLast!
          item.pkg ++ "." ++ stageName == target)
      if !matching.isEmpty then
        for candidate in matching do
          edges := (if order.before then (decl.identity,candidate.identity) else (candidate.identity,decl.identity)) :: edges
        continue
    let resolved := mod.lookup target <|> ((all.flatMap (·.decls)).find? (fun other => other.owner ++ "." ++ other.name.text == target))
    match resolved with
    | some other =>
      if sameClass decl other then
        edges := (if order.before then (decl.identity, other.identity) else (other.identity, decl.identity)) :: edges
      else errors := ⟨order.target.pos,"missing-order","先后约束的目标不属于同类声明"⟩ :: errors
    | none =>
      let explicitlyAbsent := target.contains '.' && !(all.any (fun other => target.startsWith (other.pkg ++ ".")))
      unless order.optional && explicitlyAbsent do
        errors := ⟨order.target.pos,"missing-order",s!"找不到先后约束的目标 `{target}`"⟩ :: errors
  return (edges,errors.reverse)

private def patchOrderIssues (all : List Module) (mod : Module) : List Issue := Id.run do
  let names := all.flatMap fun owner => owner.adjustments.map fun patch => owner.pkg ++ "." ++ patch.name.text
  let mut edges : List (String × String) := []
  let mut errors := []
  for owner in all do
    for patch in owner.adjustments do
      let name := owner.pkg ++ "." ++ patch.name.text
      for order in patch.orders do
        let target := if order.target.text.contains '.' then order.target.text else owner.pkg ++ "." ++ order.target.text
        if names.contains target then
          edges := (if order.before then (name,target) else (target,name)) :: edges
        else if !(order.optional && !(all.any fun item => target.startsWith (item.pkg ++ "."))) && mod.adjustments.any (fun p => owner.pkg == mod.pkg && p.name.text == patch.name.text && p.name.pos == patch.name.pos) then
          errors := ⟨patch.name.pos,"missing-order","找不到先后约束的补丁目标"⟩ :: errors
  for patch in mod.adjustments do
    let name := mod.pkg ++ "." ++ patch.name.text
    let mut reached := [name]
    for _ in [:edges.length] do
      let next := edges.filterMap fun (src,dst) => if reached.contains src then some dst else none
      if next.contains name then
        errors := ⟨patch.name.pos,"order-cycle","补丁的先后约束成环"⟩ :: errors
        break
      if next.all reached.contains then break
      reached := (next ++ reached).eraseDups
  return errors.reverse

def orderIssues (all : List Module) (mod : Module) : List Issue := Id.run do
  let edges := all.flatMap (fun item => item.decls.flatMap (fun decl => (predecessors item decl all).1))
  let mut out := []
  for decl in mod.decls do
    out := out ++ (predecessors mod decl all).2
    let mut reached := [decl.identity]
    for _ in [:edges.length] do
      let next := edges.filterMap (fun (src,dst) => if reached.contains src then some dst else none)
      if next.contains decl.identity then
        out := out ++ [⟨decl.name.pos,"order-cycle",s!"`{decl.name.text}` 的先后约束成环"⟩]
        break
      if next.all reached.contains then break
      reached := (next ++ reached).eraseDups
  return out ++ patchOrderIssues all mod

end Front
