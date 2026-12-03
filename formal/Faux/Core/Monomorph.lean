import Faux.Core.Link

namespace Faux.Core
open Lean

/-! 装载期的实例闭包检查（对应 Rust `compiler/src/monomorph.rs`）。

规范 `lang/核心形.md` 第 85–86 行把「按实际用到的实例判定 impl 冲突」「受约束形参的
断言」「多态递归的有限性」都列为装载错误。`fauxc emit` 不做这步（发射在装载之前），
`fauxc run` 才做；本模块给 Lean 侧的装载补上同样的检查。

只对程序实际用到的有限个（接口，具体类型）对判定：每一对必须恰好有一个实现匹配，
受约束的泛型形参在每次实例化处都要能证出约束；多态递归要能在装载时证明实例有限
（环上的类型实参同构、环上没有关联类型投影、环上派发目标确定）。

所有递归都用显式预算；制品里的类型与调用嵌套深度远小于 `instanceBudget`。 -/

/-- 一次实例化的边：直接调用的类型实参，或接口方法调用的（规则，接收者）。 -/
inductive InstanceEdge where
  | direct (types : List Ty)
  | method (rule : Nat) (receiver : Ty)
  deriving BEq, Repr

/-- 实例闭包里的一帧：正在实例化的声明、实际类型实参、默认值根、来边。 -/
structure Frame where
  decl : Decl
  actuals : List Ty
  defaults : List String
  edge : Option InstanceEdge

/-- 待处理的实例化工作项。 -/
inductive Pending where
  /-- 实例化一个声明（对应 Rust `Loader::visit`）。 -/
  | visit (decl : Decl) (actuals : List Ty) (defaults : List String)
      (edge : Option InstanceEdge) (site : Option Source)
  /-- 遍历一组节点（对应 Rust `Loader::nodes`）。 -/
  | nodes (ownerDecl : Decl) (bindings : Bindings) (owner : Option Id) (nodes : List Node)
  /-- 退出当前活动帧。 -/
  | pop

/-- 检查状态。 -/
structure Loader where
  declarations : List Decl
  rules : List Rule
  patches : List Patch
  calls : List (Id × List Id)
  reaches : List (Id × List Id) := []
  seen : List (Id × List Ty × List String) := []
  active : List Frame := []
  closures : List (Id × List Ty) := []

/-- 装载错误：把节点位置接到消息前面（Rust 的 `failure`）。 -/
def siteMessage (site : Option Source) (message : String) : String :=
  match site with
  | some site => s!"{site.file}:{site.line}:{site.column}: 装载失败：{message}"
  | none => "装载失败：" ++ message

def showDeclName (id : Id) : String := id.pkg ++ "." ++ id.name

def showImpls (rules : List Rule) (indices : List Nat) : String :=
  if indices.isEmpty then "无" else String.intercalate "、" (indices.filterMap fun index =>
    (rules[index]?).map fun rule => showDeclName rule.id)

/-- 环上是否出现关联类型投影。 -/
def containsProjectionFuel : Nat → Ty → Bool
  | 0, _ => false
  | fuel+1, ty => match ty with
    | .assoc _ _ _ => true
    | .app head arg => containsProjectionFuel fuel head || containsProjectionFuel fuel arg
    | .args slots => slots.any fun slot => containsProjectionFuel fuel slot.ty
    | .fn params result _ => params.any (fun param => containsProjectionFuel fuel param.1) ||
        containsProjectionFuel fuel result
    | _ => false

def containsProjection (ty : Ty) : Bool := containsProjectionFuel instanceBudget ty

/-- 类型里是否含类型变量（决定派发目标能否在装载时定下来）。 -/
def symbolicFuel : Nat → Ty → Bool
  | 0, _ => false
  | fuel+1, ty => match ty with
    | .var _ => true
    | .app head arg => symbolicFuel fuel head || symbolicFuel fuel arg
    | .fn params result _ => params.any (fun param => symbolicFuel fuel param.1) ||
        symbolicFuel fuel result
    | _ => false

def symbolic (ty : Ty) : Bool := symbolicFuel instanceBudget ty

/-- 两条规则是否可能匹配同一类型（保守）。 -/
def mightMatchFuel : Nat → Ty → Ty → Bool
  | 0, _, _ => false
  | fuel+1, pattern, receiver => match pattern, receiver with
    | .var _, _ | _, .var _ => true
    | .app head arg, .app otherHead otherArg =>
      mightMatchFuel fuel head otherHead && mightMatchFuel fuel arg otherArg
    | _, _ => pattern == receiver

def mightMatch (pattern receiver : Ty) : Bool := mightMatchFuel instanceBudget pattern receiver

/-- 选出唯一匹配的实现；零个或多个都按 Rust 的措辞报装载错误。
返回规则在 `rules` 里的下标与匹配到的绑定。 -/
def selectOne (rules : List Rule) (iface : Id) (ty : Ty) (site : Option Source) :
    Except String (Nat × Bindings) := do
  let candidates : List (Rule × Nat) := rules.zipIdx.filter fun (rule,_) => rule.impl.iface == iface
  let matched : List (Rule × Nat × Bindings) := candidates.filterMap fun (rule,index) =>
    (matchWith rule ty [] rules).map fun bindings => (rule,index,bindings)
  match matched with
  | [(_,index,bindings)] => return (index,bindings)
  | [] =>
    throw (siteMessage site s!"不满足接口约束（缺少实现）：接口 `{showDeclName iface}`，具体类型 `{(toJson ty).compress}`；候选实现：{showImpls rules (candidates.map Prod.snd)}")
  | many =>
    throw (siteMessage site s!"实现冲突：接口 `{showDeclName iface}`，具体类型 `{(toJson ty).compress}`；匹配实现：{showImpls rules (many.map (fun (_,index,_) => index))}")

/-- 化简关联类型投影（对应 Rust 的 `Loader::project`）。 -/
def projectFuel (rules : List Rule) (site : Option Source) (path : List (Id × Ty)) :
    Nat → Ty → Except String Ty
  | 0, _ => throw (siteMessage site "关联类型投影嵌套过深")
  | fuel+1, ty => match ty with
    | .app head arg => do
      let head ← projectFuel rules site path fuel head
      let arg ← projectFuel rules site path fuel arg
      return .app head arg
    | .args slots => do
      let slots ← slots.mapM fun slot => do
        return {slot with ty := ← projectFuel rules site path fuel slot.ty}
      return .args slots
    | .fn params result escaping => do
      let params ← params.mapM fun (ty,mode) => do
        return (← projectFuel rules site path fuel ty,mode)
      let result ← projectFuel rules site path fuel result
      return .fn params result escaping
    | .assoc source iface name => do
      let owner ← projectFuel rules site path fuel source
      let (index,bindings) ← selectOne rules iface owner site
      let rule ← match rules[index]? with
        | some rule => pure rule
        | none => throw (siteMessage site "实现下标越界")
      let goal := (iface,owner)
      if path.contains goal then throw (siteMessage site "关联类型投影成环")
      let item ← match rule.impl.assoc.lookup name with
        | some item => pure item
        | none => throw (siteMessage site s!"找不到关联类型 `{name}`")
      projectFuel rules site (goal :: path) fuel (specialize bindings item)
    | ty => pure ty

/-- 声明体、默认值表与所属补丁里出现的所有调用目标（对应 Rust 的 `calls`）。 -/
def callTargets (rules : List Rule) (decl : Decl) (patches : List Patch) : List Id := Id.run do
  let nodes := decl.defaultNodes ++ (decl.body.map Body.nodes).getD [] ++
    (patches.filter (·.target.decl == decl.id)).flatMap fun patch => (patch.body.map Body.nodes).getD []
  let mut targets : List Id := []
  for node in nodes do
    match node.op with
    | .makeFn target => targets := target :: targets
    | .apply plan | .start plan | .schedule plan =>
      match plan.target with
      | .decl id => targets := id :: targets
      | .method iface name _ =>
        for rule in rules do
          if rule.impl.iface == iface then
            if let some id := rule.impl.methods.lookup name then targets := id :: targets
    | _ => pure ()
  return targets.eraseDups

/-- 从某个声明出发、沿实例化图能到达的声明集合。 -/
def reachableOf (calls : List (Id × List Id)) (seed : Id) : List Id :=
  (List.range (calls.length + 1)).foldl (fun found _ =>
    (found ++ found.flatMap fun key => (calls.lookup key).getD []).eraseDups) [seed]

/-- 沿环把起点声明的类型形参映射一圈（对应 Rust 的 `cycle_mapping`）。 -/
def cycleMapping (first : Decl) (edges : List (Decl × InstanceEdge)) (rules : List Rule) :
    Option Bindings := do
  let mut mapping : Bindings := first.generics.map fun param => (param.name, .var param.name)
  let assumptions : List Proof := first.generics.flatMap fun param =>
    param.bounds.map fun iface => (iface, .var param.name)
  for edgeItem in edges do
    match edgeItem with
    | (decl, .direct types) =>
      mapping := (decl.generics.map (fun param => param.name)).zip (types.map (specialize mapping))
    | (_, .method index receiver) =>
      let rule ← rules[index]?
      let receiver := specialize mapping receiver
      -- 接收者还是符号时，若另一条同接口规则也可能匹配，就定不下派发目标。
      if symbolic receiver && rules.zipIdx.any (fun (candidate,candidateIndex) =>
          candidateIndex != index && candidate.impl.iface == rule.impl.iface &&
            mightMatch candidate.impl.forTy receiver) then
        failure
      let bindings ← matchWith rule receiver assumptions rules
      mapping := (rule.generics.map (fun param => param.name)).zip
        (rule.generics.map fun param => (bindings.lookup param.name).getD (.var param.name))
  return mapping

/-- 环上每个旋转位置都试一遍；任一圈同构就通过（对应 Rust 的 `check_cycle`）。 -/
def checkCycle (path : List Frame) (closing : InstanceEdge) (rules : List Rule) :
    Except String Unit := do
  let first ← match path.head? with
    | some frame => pure frame
    | none => throw "无法证明实例有限：空的实例化环"
  let edges : List (Decl × InstanceEdge) :=
    (path.drop 1).map (fun frame => (frame.decl, frame.edge.getD (.direct []))) ++
      [(first.decl, closing)]
  if edges.any fun (_,edge) => match edge with
      | .direct types => types.any containsProjection
      | .method _ receiver => containsProjection receiver then
    throw "无法证明实例有限：环上有关联类型投影"
  let mut decided := false
  for (frame, start) in path.zipIdx do
    let rotated := (edges.drop start) ++ (edges.take start)
    match cycleMapping frame.decl rotated rules with
    | none => pure ()
    | some mapping =>
      decided := true
      let actuals : Bindings := (frame.decl.generics.map (fun param => param.name)).zip frame.actuals
      let unchanged := (frame.decl.generics.zip frame.actuals).all fun (param,original) =>
        match mapping.lookup param.name with
        | some ty => specialize actuals ty == original
        | none => false
      let values := mapping.map Prod.snd
      let names := mapping.map Prod.fst
      let pureRenaming := mapping.length == frame.decl.generics.length &&
        values.all (fun ty => match ty with
          | .var name => names.contains name
          | _ => false) &&
        names.eraseDups.length == names.length
      if unchanged || pureRenaming then return ()
  if decided then throw "多态递归的类型实参不同构"
  throw "无法证明实例有限：环上派发目标不定"

/-- 收集默认值树的节点（对应 Rust 的 `default_tree`）。
旧制品把默认树放在 `body.nodes` 里（`defaultNodes` 为空），与 `Eval`/`Link` 的
`if defaultNodes.isEmpty then 用 body.nodes` 规则一致。 -/
def defaultTreeNodes (decl : Decl) (root : String) : Except String (List Node) := do
  let table := if decl.defaultNodes.isEmpty then (decl.body.map Body.nodes).getD [] else decl.defaultNodes
  let mut pending := [root]
  let mut nodes : List Node := []
  let mut seen : List String := []
  while let some child := pending.head? do
    pending := pending.tail
    if seen.contains child then continue
    seen := child :: seen
    let node ← match table.find? (·.key == child) with
      | some node => pure node
      | none => throw s!"缺默认值节点：{child}"
    pending := pending ++ node.edges.map Edge.child
    nodes := nodes ++ [node]
  return nodes

/-- 处理一组节点：投影各节点类型，并把被调声明与嵌套补丁体作为新的工作项。
返回更新后的状态与要排在当前工作项后面的新工作项。 -/
def nodeWork (state : Loader) (ownerDecl : Decl) (bindings : Bindings) (owner : Option Id) :
    List Node → Except String (Loader × List Pending)
  | [] => pure (state, [])
  | node :: rest => do
    let site := some node.site
    let _ ← projectFuel state.rules site [] instanceBudget (specialize bindings node.ty)
    let mut state := state
    let mut extra : List Pending := []
    match node.op with
    | .makeFn target =>
      let callee ← match state.declarations.find? (·.id == target) with
        | some callee => pure callee
        | none => throw (siteMessage site s!"函数值目标 `{showDeclName target}` 不存在")
      let types := callee.generics.map fun param => Ty.var param.name
      let actuals ← types.mapM fun ty => match ty with
        | .var name => match bindings.lookup name with
          | some ty => pure ty
          | none => throw (siteMessage site s!"函数值缺少泛型实参 `{name}`")
        | _ => throw (siteMessage site "函数值泛型实参不是变量")
      state := {state with closures := (target,actuals) :: state.closures}
      extra := extra ++ [.visit callee actuals [] (some (.direct types)) site]
    | .apply plan | .start plan | .schedule plan =>
      let (id,actuals,edge) ← match plan.target with
        | .decl id =>
          let actuals ← plan.types.mapM fun ty =>
            projectFuel state.rules site [] instanceBudget (specialize bindings ty)
          pure (id,actuals,some (.direct plan.types))
        | .method iface name selfTy =>
          let ty ← projectFuel state.rules site [] instanceBudget (specialize bindings selfTy)
          let (index,bindings2) ← selectOne state.rules iface ty site
          let rule ← match state.rules[index]? with
            | some rule => pure rule
            | none => throw (siteMessage site "实现下标越界")
          let id ← match rule.impl.methods.lookup name with
            | some id => pure id
            | none => throw (siteMessage site s!"找不到接口方法 `{name}`")
          let actuals := rule.generics.map fun param =>
            (bindings2.lookup param.name).getD (.var param.name)
          pure (id,actuals,some (.method index selfTy))
      match state.declarations.find? (·.id == id) with
      | none => pure ()
      | some callee =>
        let defaults := (plan.slots.filter fun (_,origin) => origin == .defaultValue).filterMap
          fun (key,_) => (callee.api.params.find? (·.key == key)).bind (·.defaultRoot)
        extra := extra ++ [.visit callee actuals defaults edge site]
    | _ => pure ()
    let patches := state.patches.filter fun patch =>
      owner == some patch.target.decl && patch.target.key == node.key
    for patch in patches do
      match patch.body with
      | none => pure ()
      | some body => extra := extra ++ [.nodes ownerDecl bindings none body.nodes]
    let (next, later) ← nodeWork state ownerDecl bindings owner rest
    return (next, extra ++ later)

/-- 实例化一个声明（对应 Rust `Loader::visit`）。 -/
def visitWork (state : Loader) (decl : Decl) (actuals : List Ty) (defaults : List String)
    (edge : Option InstanceEdge) (site : Option Source) : Except String (Loader × List Pending) := do
  let mut repeats := false
  if let some edge := edge then
    let indices := (state.active.zipIdx.filter fun (frame,_) => frame.decl.id == decl.id).map Prod.snd
    for index in indices do
      checkCycle (state.active.drop index) edge state.rules
      match state.active[index]? with
      | some ancestor =>
        if ancestor.actuals == actuals && ancestor.defaults == defaults then repeats := true
      | none => pure ()
  if repeats then return (state, [])
  let identity := decl.id
  let reachable := (state.reaches.lookup identity).getD (reachableOf state.calls identity)
  let mut current := {state with reaches := (identity,reachable) :: state.reaches}
  let guarded := current.active.any fun frame => reachable.contains frame.decl.id
  let triple := (identity,actuals,defaults)
  if !guarded && current.seen.contains triple then return (current, [])
  current := {current with seen := triple :: current.seen}
  let bindings : Bindings := (decl.generics.map (fun param => param.name)).zip actuals
  if decl.generics.length != bindings.length then
    throw (siteMessage site "泛型实参数量不符")
  -- 受约束的形参必须在每个实例化处都能证出约束。
  for param in decl.generics do
    let value := (bindings.lookup param.name).getD (.var param.name)
    for bound in param.bounds do
      let _ ← selectOne current.rules bound value site
  -- 接口里的类型都要能在装载时投影成具体类型。
  let _ ← projectFuel current.rules site [] instanceBudget (specialize bindings decl.api.result)
  for slot in decl.api.params do
    let _ ← projectFuel current.rules site [] instanceBudget (specialize bindings slot.ty)
  let frame : Frame := {decl, actuals := decl.generics.map fun param =>
    (bindings.lookup param.name).getD (.var param.name), defaults, edge}
  current := {current with active := current.active ++ [frame]}
  let mut work : List Pending := []
  for root in defaults do
    let nodes ← defaultTreeNodes decl root
    work := work ++ [.nodes decl bindings (some decl.id) nodes]
  match decl.body with
  | none => pure ()
  | some body => work := work ++ [.nodes decl bindings (some decl.id) body.nodes]
  let entryPatches := current.patches.filter fun patch =>
    patch.target.decl == decl.id && patch.target.key == "$entry"
  for patch in entryPatches do
    match patch.body with
    | none => pure ()
    | some body => work := work ++ [.nodes decl bindings none body.nodes]
  return (current, work ++ [.pop])

/-- 按工作项推进（燃料保证终止）。 -/
def runWork (fuel : Nat) (state : Loader) (work : List Pending) : Except String Loader :=
  match fuel with
  | 0 => throw "实例推导嵌套过深"
  | fuel+1 =>
    match work with
    | [] => pure state
    | item :: rest => do
      match item with
      | .pop => runWork fuel {state with active := state.active.dropLast} rest
      | .visit decl actuals defaults edge site =>
        let (next, extra) ← visitWork state decl actuals defaults edge site
        runWork fuel next (extra ++ rest)
      | .nodes ownerDecl bindings owner nodes =>
        let (next, extra) ← nodeWork state ownerDecl bindings owner nodes
        runWork fuel next (extra ++ rest)

/-- 实例闭包：所有实际用到的（声明，类型实参）。 -/
def closureInstances (artifacts : List Artifact) : Except String (List (Id × List Ty)) := do
  let declarations := artifacts.flatMap Artifact.decls
  let patches := artifacts.flatMap Artifact.patches
  let rules := rulesOf declarations
  let methods : List Id := (rules.flatMap fun rule => rule.impl.methods.map Prod.snd).eraseDups
  let calls := declarations.map fun decl => (decl.id, callTargets rules decl patches)
  let fuel := declarations.length + instanceBudget + 100
  let mut state : Loader := {declarations, rules, patches, calls}
  for decl in declarations do
    if decl.generics.isEmpty && decl.body.isSome && !methods.contains decl.id then
      state ← runWork fuel state [.visit decl [] [] none none]
  let extensions := artifacts.flatMap fun artifact =>
    artifact.decls.flatMap (·.members) ++ artifact.extensions.flatMap (·.members)
  for tree in extensions.filterMap (·.fallbackTree) do
    -- 回退表达式树没有所属声明的形参作用域，按 Rust 用空绑定走一遍。
    let owner : Decl := {id := tree.decl, kind := .function}
    state ← runWork fuel state [.nodes owner [] none tree.body.nodes]
  return state.closures.eraseDups

/-- 装载期实例检查的入口（对应 Rust 的 `validate_instances`）。 -/
def validateInstances (artifacts : List Artifact) : Check Unit :=
  (closureInstances artifacts).map fun _ => ()

end Faux.Core
