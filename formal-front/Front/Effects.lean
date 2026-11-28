import Front.Check

namespace Front
open Faux.Core

private inductive Vertex where
  | body (id : Faux.Core.Id)
  | advice (id : Faux.Core.Id) (index : Nat)
  | defaultValue (id : Faux.Core.Id) (index : Nat)
  | fieldDefault (id : Faux.Core.Id) (field : String)
  deriving BEq

private structure Sources where
  world : Bool := false
  suspend : Bool := false
  calls : List Vertex := []
  writes : Bool := false
  resources : List Token := []

private def Vertex.display : Vertex → String
  | .body decl => decl.pkg ++ "." ++ decl.name
  | .advice decl index => s!"{decl.pkg}.{decl.name}[通知 {index}]"
  | .defaultValue decl index => s!"{decl.pkg}.{decl.name}[默认参数 {index}]"
  | .fieldDefault decl field => s!"{decl.pkg}.{decl.name}.{field}[默认值]"

private def Sources.merge (left right : Sources) : Sources :=
  ⟨left.world || right.world, left.suspend || right.suspend, left.calls ++ right.calls, left.writes || right.writes,
   left.resources ++ right.resources⟩

private def worldPlace : Term → Bool
  | .atom root => root.text == "world"
  | .project base _ | .index _ base _ | .marked _ base | .optional _ base => worldPlace base
  | _ => false

private def collectTerm (mod : Module) : Nat → Term → Sources
  | 0, _ => {}
  | fuel+1, term => Id.run do
    let recur := collectTerm mod fuel
    match term with
    | .ifAlias _ probe yes no => return ((recur probe).merge (recur yes)).merge ((no.map recur).getD {})
    | .assignmentBlock _ target value => return ((recur target).merge (recur value)).merge {writes := worldPlace target}
    | .registration _ key value => return (recur key).merge (recur value)
    | .labelled _ value => return recur value
    | .valueBlock _ value | .escapeBlock _ value => return (value.map recur).getD {}
    | .atom _ => return {}
    | .project (.atom root) field => return if root.text == "world" then {world := true, resources := [field]} else {}
    | .project base _ | .negative _ base | .borrow _ base | .optional _ base | .marked _ base => return recur base
    | .binary _ left right | .index _ left right => return (recur left).merge (recur right)
    | .call name args =>
      if name.text == "schedule" && (mod.lookup name.text).isNone then
        if let [.call target supplied,.labelled _ frames] := args then
          let facts := supplied.foldl (fun found arg => found.merge (recur arg)) ((recur frames).merge {world := true, writes := true})
          if let some action := mod.lookup target.text then
            if let .ok slots := argumentSlots target.pos action.params supplied then
              return facts.merge {calls := slots.defaults.map (.defaultValue action.identity ·)}
          return facts
      let found := args.foldl (fun (acc : Sources) arg => acc.merge (recur arg)) {}
      let some decl := mod.lookup name.text | return found.merge {world := ["spawn","destroy"].contains name.text, writes := ["spawn","destroy"].contains name.text}
      let .ok slots := argumentSlots name.pos decl.params args | return found
      let defaults := slots.defaults.map (.defaultValue decl.identity ·)
      return found.merge {calls := .body decl.identity :: defaults}
    | .memberCall base member args =>
      if let .atom owner := base then
        let path := owner.text ++ "." ++ member.text
        if (mod.lookup path).any (·.kind == .function) then return recur (.call {member with text := path} args)
        if path == "world.snapshot" then return {world := true}
      let variant := match base with
        | .atom owner => (mod.lookup owner.text).any (·.kind == .variant)
        | _ => false
      let found := args.foldl (fun acc arg => acc.merge (recur arg)) (recur base)
      return found.merge {world := !variant && ["add","remove","has"].contains member.text, writes := !variant && ["add","remove"].contains member.text}
    | .aggregate _ _ args => return args.foldl (fun acc arg => acc.merge (recur arg)) {}
    | .record name fields =>
      let found := fields.foldl (fun acc field => acc.merge (recur field.2)) {}
      let some decl := mod.lookup name.text | return found
      let defaults := decl.fieldDefaults.filterMap fun (field,_) =>
        if fields.any (fun supplied => supplied.1.text == field) then none
        else some (.fieldDefault decl.identity field)
      return found.merge {calls := defaults}
    | .choose _ subject arms => return arms.foldl (fun acc arm => acc.merge (recur arm.2)) (recur subject)

private def collectBlock (mod : Module) (exprFuel : Nat) : Nat → List Command → Sources
  | 0, _ => {}
  | fuel+1, body =>
    let term := collectTerm mod exprFuel
    let block := collectBlock mod exprFuel fuel
    let clauses := fun (conditions : List Condition) => conditions.foldl (fun (acc : Sources) condition =>
      acc.merge <| match condition with | .test expr | .bind _ _ expr => term expr) {}
    body.foldl (fun acc cmd => acc.merge <|
      match cmd with
      | .anchored _ inner => block [inner]
      | .bind _ _ _ init | .alias _ init | .eval init => term init
      | .assign target _ value => ((term target).merge (term value)).merge {writes := worldPlace target}
      | .register _ _ key value => (term key).merge (term value)
      | .ret _ value => (value.map term).getD {}
      | .loopExit _ => {}
      | .suspend .. => {suspend := true}
      | .startTask _ target args =>
        let facts := args.foldl (fun found arg => found.merge (term arg)) {world := true, writes := true}
        if let some decl := mod.lookup target.text then
          match argumentSlots target.pos decl.params args with
          | .ok slots => facts.merge {calls := slots.defaults.map (.defaultValue decl.identity ·)}
          | .error _ => facts
        else facts
      | .inputs _ _ inner => block inner
      | .collectionEach _ source inner => (term source).merge (block inner)
      | .queryEach _ _ _ _ inner => (block inner).merge {world := true}
      | .events _ _ inner => (block inner).merge {world := true}
      | .emit _ value => (term value).merge {world := true, writes := true}
      | .range _ first last inner => ((term first).merge (term last)).merge (block inner)
      | .whileDo test inner => (term test).merge (block inner)
      | .repeatDo inner | .cleanup inner => block inner
      | .withTicket _ issuer inner => (term issuer).merge (block inner)
      | .conditional _ tests yes no => ((clauses tests).merge (block yes)).merge (block no)
      | .guardElse _ tests other => (clauses tests).merge (block other)) {}

private def declarationSources (mod : Module) (decl : Signature) : List (Vertex × Sources) := Id.run do
  let expr := fun tokens => (initializer decl tokens).toOption.map (collectTerm mod (tokens.length+1))
  let paramDefaults := decl.params.zipIdx.filterMap fun (param,index) => do
    return (.defaultValue decl.identity index, ← expr (← param.initial))
  let defaults := paramDefaults ++ (decl.fieldDefaults.filterMap fun (field,tokens) => do
    return (.fieldDefault decl.identity field, ← expr tokens))
  let body := if let some tokens := decl.body then
      ((commands mod.pkg decl.vars).run ⟨tokens,decl.name.pos⟩).toOption.map
        (fun (body,_) => collectBlock mod (tokens.length+1) (tokens.length+1) body)
    else if let some tokens := decl.initial then expr tokens else some {}
  if let some sources := body then return (.body decl.identity,sources) :: defaults
  return defaults

def emittedEffects (modules : List Module) : List (Faux.Core.Id × Effects) := Id.run do
  let graph := modules.flatMap fun item => item.decls.flatMap (declarationSources item)
  let mut values := graph.map fun (vertex,facts) => (vertex, Effects.mk facts.world facts.writes facts.suspend)
  for _ in [:graph.length] do
    let next := graph.map fun (vertex,facts) => (vertex, facts.calls.foldl (fun acc target =>
      match values.lookup target with
      | none => acc
      | some called => Effects.mk (acc.read || called.read) (acc.write || called.write) (acc.suspend || called.suspend))
      (Effects.mk facts.world facts.writes facts.suspend))
    if next == values then break
    values := next
  return values.filterMap fun (vertex,effects) => match vertex with | .body target => some (target,effects) | _ => none

def constantEffectIssues (modules : List Module) (mod : Module) : List Issue := Id.run do
  let mut graph := modules.flatMap fun item => item.decls.flatMap (declarationSources item)
  let mut sourceWorld := graph.filterMap fun (vertex,direct) => if direct.world then some vertex else none
  for _ in [:graph.length] do
    let next := graph.filterMap fun (vertex,direct) =>
      if !sourceWorld.contains vertex && direct.calls.any sourceWorld.contains then some vertex else none
    if next.isEmpty then break
    sourceWorld := next ++ sourceWorld
  for owner in modules do
    for patch in owner.adjustments do
      if let some target := owner.lookup patch.target.text then
        for (advice,index) in patch.advice.zipIdx do
          if let .ok (commands,_) := (commands owner.pkg target.vars).run ⟨advice.body,advice.op.pos⟩ then
            let vertex := Vertex.advice ⟨owner.pkg,patch.name.text⟩ index
            let facts := collectBlock owner (advice.body.length+1) (advice.body.length+1) commands
            graph := (vertex,facts) :: (.body target.identity,{calls := [vertex]}) :: graph
  let mut world := graph.filterMap fun (vertex,direct) => if direct.world then some vertex else none
  let mut writes := graph.filterMap fun (vertex,direct) => if direct.writes then some vertex else none
  let mut paths := graph.filterMap fun (vertex,direct) => if direct.suspend then some (vertex,[vertex]) else none
  for _ in [:graph.length] do
    let nextWorld := graph.filterMap fun (vertex,direct) =>
      if !world.contains vertex && direct.calls.any world.contains then some vertex else none
    let nextSuspend := graph.filterMap fun (vertex,direct) => do
      guard (paths.lookup vertex).isNone
      let path ← direct.calls.findSome? (fun callee => paths.lookup callee)
      return (vertex,vertex :: path)
    let nextWrites := graph.filterMap fun (vertex,direct) =>
      if !writes.contains vertex && direct.calls.any writes.contains then some vertex else none
    if nextWorld.isEmpty && nextSuspend.isEmpty && nextWrites.isEmpty then break
    world := nextWorld ++ world
    writes := nextWrites ++ writes
    paths := nextSuspend ++ paths
  let suspend := paths.map Prod.fst
  let mut issues := []
  for patch in mod.adjustments do
    if let some tokens := patch.condition then
      if let some target := mod.lookup patch.target.text then
        if let .ok term := initializer target tokens then
          let facts := collectTerm mod (tokens.length+1) term
          if facts.writes || facts.calls.any writes.contains then
            issues := ⟨term.atPos,"when-effects","补丁条件不能改世界"⟩ :: issues
          if facts.suspend || facts.calls.any suspend.contains then
            issues := ⟨term.atPos,"suspend","补丁条件不能让出"⟩ :: issues
  for decl in mod.decls do
    for (_,facts) in declarationSources mod decl do
      for field in facts.resources do
        if (mod.lookup field.text).isNone then
          issues := ⟨field.pos,"scope",s!"找不到资源 `{field.text}`"⟩ :: issues
    if decl.pureSource && sourceWorld.contains (.body decl.identity) then
      issues := ⟨decl.name.pos,"pure-world","标注 pure 的源码不能读写世界"⟩ :: issues
    if decl.noSuspend || (decl.kind == .system && mod.domain == .view) then
      if let some path := paths.lookup (.body decl.identity) then
        let witness := String.intercalate " → " ((path.map Vertex.display) ++ ["yield"])
        issues := ⟨decl.name.pos,"suspend","同步边界不能让出：" ++ witness⟩ :: issues
  for extension in mod.extensions do
    if let some shape := mod.lookup extension.target.text then
      for member in extension.members do
        if let .variant name _ (some tokens) := member then
          if let .ok term := initializer shape tokens then
            let sources := collectTerm mod (tokens.length+1) term
            if sources.world || sources.calls.any world.contains then
              issues := ⟨name.pos,"fallback-effects","回退不能直接或间接读写世界"⟩ :: issues
            else if sources.suspend || sources.calls.any suspend.contains then
              issues := ⟨name.pos,"suspend","回退不能让出"⟩ :: issues
  return issues.reverse ++ (mod.decls.filterMap fun decl =>
    if [Kind.constant,.entry,.generator].contains decl.kind then
      let context := if decl.kind == .constant then "常量的初值" else "数据阶段"
      if world.contains (.body decl.identity) then some ⟨decl.name.pos,"build-effects",context ++ "不能读写世界"⟩
      else if suspend.contains (.body decl.identity) then some ⟨decl.name.pos,"suspend",context ++ "不能让出"⟩
      else none
    else none)

end Front
