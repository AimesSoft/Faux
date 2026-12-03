import Faux.Core.Eval
import Faux.Core.Verify

namespace Faux.Core
open Lean

abbrev Job := Eval Datum
structure Session where
  world : Work := {}
  sleeping : List Job := []
  ready : List Launch := []
  published : List (Nat × EventValue) := []
  setupEvents : List EventValue := []
  fault : Option Fault := none
  failedInputs : List Val × List (Id × Val) := ([],[])
  viewErrors : List Fault := []
  segmentCount : Nat := 0

def systemOrder (prog : Program) : Check (List Decl) := do
  let stages ← topo Decl.id Decl.after (prog.ds.filter (·.kind == .stage))
  let systems := prog.ds.filter (·.kind == .system)
  let phases := none :: stages.map (some ∘ Decl.id)
  require (systems.all fun sys => phases.contains sys.stage) "system phase missing"
  let mut ordered := []
  for phase in phases do
    let group := (systems.filter (·.stage == phase)).map fun d => {d with after := d.after.filter fun key => !ordered.any (fun (old : Decl) => old.id == key)}
    ordered := ordered ++ (← topo Decl.id Decl.after group)
  return ordered

structure Input where
  type : String
  value : Json
  deriving FromJson

inductive Control where
  | retry | snapshot | load (artifacts : List String)
  deriving FromJson

structure Script where
  frames : Nat
  inputs : List (List Json) := []
  typedInputs : Option (List (List Input)) := none
  setup : Option String := none
  control : Option (List Control) := none
  fuel : Nat := 5000000
  budget : Nat := 10000000
  depth : Nat := 1024
  deriving FromJson

def launch (prog : Loaded) (depth : Nat) (job : Launch) : Job := do
  let d ← checkedAt job.target default (lookup prog.ds job.target)
  let b ← checkedAt d.id default (need d.body "entry has no body")
  call prog (eval prog depth) d b job.args job.metered

def drain (prog : Loaded) (depth : Nat) (previous : List (Nat × EventValue)) : Nat → Nat → List Job → Session → Except Fault Session
  | _, position, [], tx => return {tx with world.visibleEvents := tx.published.map Prod.snd, segmentCount := position}
  | 0, position, _::_, _ => throw {message := "abandoned", owner := default, site := default, segment := position}
  | limit+1, position, job::jobs, tx => do
    let visible := ((previous.filter (·.1 >= position)) ++ tx.published).map Prod.snd
    let (work, later) ← match job {tx.world with visibleEvents := visible} with
      | .done (.ok _) st => pure (st,tx.sleeping)
      | .sleep st resume => pure (st,tx.sleeping ++ [(show Job from resume)])
      | .done (.error (.fault f)) _ => throw {f with segment := position}
      | .done (.error _) _ => throw {message := "escaped control", owner := default, site := default, segment := position}
    let published := tx.published ++ work.pendingEvents.map (position,·)
    drain prog depth previous limit (position+1) (jobs ++ work.started.map (launch prog depth))
      {tx with world := {work with pendingEvents := [], started := []}, sleeping := later, published}

def Work.commitRequests (state : Work) : Work :=
  {state with saves := [], log := state.log ++ state.saves.map fun (issued,slot) =>
    if issued == slot then s!"第 {state.frame} 帧：已存档到「{slot}」" else
      s!"第 {state.frame} 帧：拒绝存档。票是发给「{issued}」的，请求写的是「{slot}」"}

def commitOrStop (checkpoint : Session) : Except Fault Session → Session
  | .error fault => {checkpoint with fault := some fault}
  | .ok next => {next with world := {next.world.commitRequests with frame := checkpoint.world.frame+1}}

theorem fault_restores_checkpoint (checkpoint : Session) (f : Fault) :
    (commitOrStop checkpoint (.error f)).world = checkpoint.world ∧
    (commitOrStop checkpoint (.error f)).sleeping = checkpoint.sleeping := ⟨rfl,rfl⟩

def frame (prog : Loaded) (systems : List Decl) (s : Script) (inputs : List Val) (ck : Session)
    (typedInputs : List (Id × Val) := []) : Session := Id.run do
  if ck.fault.isSome then return ck
  let (due,waiting) := ck.world.timers.partition (·.1 <= ck.world.frame)
  let jobs := due.map (fun t => launch prog s.depth t.2) ++ systems.map (fun d => launch prog s.depth ⟨d.id,[],false⟩) ++
    ck.sleeping ++ ck.ready.map (launch prog s.depth)
  let tx : Session := {world := {ck.world with fuel := s.fuel, budget := s.budget, timers := waiting, inputs, typedInputs}}
  let next := commitOrStop ck (drain prog s.depth ck.published (jobs.length+s.budget+1) 0 jobs tx)
  return if next.fault.isSome then {next with failedInputs := (inputs,typedInputs)} else next

def setupCall (prog : Loaded) (script : Script) (name : String) (state : Session) : Check Session := do
  let decl ← need (prog.ds.find? (fun d => d.id.pkg ++ "." ++ d.id.name == name && d.kind == .function)) "开局函数不存在"
  let start := {state.world with fuel := script.fuel, budget := script.budget, visibleEvents := []}
  let job := launch prog script.depth ⟨decl.id,[],false⟩
  let (world,later) ← match job start with
    | .done (.ok _) world => pure (world,[])
    | .sleep world resume => pure (world,[(show Job from resume)])
    | .done (.error (.fault fault)) _ => throw fault.message
    | _ => throw "开局调用控制流逸出"
  let committed := ({world with pendingEvents := [], started := []} : Work).commitRequests
  return {state with
    world := committed
    sleeping := state.sleeping ++ later
    ready := state.ready ++ world.started
    setupEvents := state.setupEvents ++ world.pendingEvents}

def postCommit (prog : Loaded) (systems : List Decl) (script : Script) (s : Session) : Session := Id.run do
  if s.fault.isSome then return s
  let mut errors := []
  let mut output := s.world.output
  for (sys,index) in systems.zipIdx do
    match launch prog script.depth ⟨sys.id,[],false⟩ {s.world with fuel := script.fuel, budget := script.budget, output := []} with
    | .done (.error (.fault f)) _ => errors := errors ++ [{f with segment := s.segmentCount+index}]
    | .done (.ok _) state => output := output ++ state.output
    | _ => pure ()
  return {s with viewErrors := errors, world.output := output}

def initial (as : List Artifact) (prog : Program) (depth budget : Nat) : Check Session := do
  let mut world : Work := {budget := budget, fuel := budget}
  for d in prog.ds do
    if d.kind == .resource then
      let v := (← need d.initial ("resource initial: " ++ d.id.label)).value
      let allocated := world.alloc (← loadInitial prog.ds d.api.result v)
      world := {world with toHeap := {allocated with resources := put world.resources d.id world.serial}}
    if d.kind == .registry then world := {world with registries := put world.registries d.id []}
  let stages ← topo Decl.id Decl.after (prog.ds.filter (·.kind == .stage))
  let gs := prog.ds.filter fun d => d.kind == .generator || d.kind == .entry
  require (gs.all fun g => stages.any (fun stage => g.stage == some stage.id)) "generator stage missing"
  let graph := stages.map fun d => (d.id,d.after)
  let patches := as.flatMap Artifact.patches
  let allBodies := bodies prog.ds patches
  let calls := allBodies.map fun (id,nodes) => (id,nodes.flatMap (fun n => n.op.refs) ++ (patches.filter (·.target.decl == id)).map Patch.id)
  let mut frozen : List (Id × Id × String × Val) := []
  for stage in stages do
    let generators ← topo Decl.id Decl.after (gs.filter (·.stage == some stage.id))
    let active := closure calls (generators.map Decl.id)
    let stagePatches := patches.filter (fun p => active.contains p.target.decl)
    let stageCode ← weaveCode prog stagePatches active.contains
    checkAdvice stageCode stagePatches
    let executable ← prepare stageCode stagePatches active.contains
    let effects := effectsOf prog.ds stagePatches
    for g in generators do require (permits {} ((effects.lookup g.id).getD {})) ("impure generator: " ++ g.id.label)
    let ggraph := generators.map fun d => (d.id,d.after)
    let previous := closure graph stage.after
    let mut proposals : List (Id × Id × String × Val) := []
    for g in generators do
      let allowed := closure ggraph g.after
      let mut tables : List (Id × Table String Val) := []
      for (_,reg,key,val) in frozen.filter (fun row => previous.contains row.1) ++ proposals.filter (fun row => allowed.contains row.1) do
        tables := put tables reg (put ((tables.lookup reg).getD []) key val)
      tables := tables.map fun (id,entries) => (id,entries.mergeSort (fun a b => a.1 <= b.1))
      match launch executable depth ⟨g.id,[],false⟩ {world with registries := tables} with
      | .done (.ok _) changed =>
        for (reg,entries) in changed.registries do
          for (key,val) in entries do
            unless ((tables.lookup reg).getD []).lookup key |>.isSome do
              proposals := (g.id,reg,key,val) :: proposals
        world := {world with budget := changed.budget, fuel := changed.fuel, output := changed.output, saves := changed.saves}
      | .done (.error (.fault f)) _ => throw ("stage " ++ stage.id.label ++ ": " ++ f.message)
      | _ => throw "generator escaped or suspended"
    for (_,reg,key,val) in proposals do
      let entries := (world.registries.lookup reg).getD []
      require ((entries.lookup key).isNone) ("freeze: duplicate " ++ reg.label ++ "/" ++ key)
      world := {world with registries := put world.registries reg ((put entries key val).mergeSort (fun a b => a.1 <= b.1))}
      frozen := (stage.id,reg,key,val) :: frozen
  return {world := world.commitRequests}

/-- 故障码。规范里只有这几类参与比较。 -/
def Fault.kind (f : Fault) := match f.message with
  | "stale position" | "absent position" | "stale parent position" | "stale root" | "absent component" | "dead entity" => "InvalidLocation"
  | "overflow" => "Overflow" | "divide-zero" => "DivideZero" | "abandoned" => "Abandoned"
  | "overlapping-inout" => "Overlap" | "fuel-exhausted" => "FuelExhausted"
  | "out-of-bounds" => "OutOfBounds" | "missing-key" => "MissingKey"
  | _ => "Internal"

def Derivation.encode : Derivation → Json
  | .layer patch index => Json.mkObj [("patch",toJson patch),("layer",toJson index)]
  | .instanceArgs types => Json.mkObj [("types",toJson types)]
  | .adjust patch => Json.mkObj [("patch",toJson patch)]

def record (prog : Program) (frameNo : Nat) (f : Fault) := Json.mkObj [("message",toJson f.message),("module",toJson f.site.pkg),
    ("kind",toJson f.kind),("segment",toJson f.segment),("semanticSite",Json.mkObj [("decl",toJson f.owner),
      ("key",toJson f.key),("path",toJson (f.derivation.map Derivation.encode)),("operation",toJson f.operation)]),
    ("file",toJson f.site.file),("line",toJson f.site.line),("col",toJson f.site.column),
    ("function",toJson f.owner.name),("frame",toJson frameNo),("isMod",toJson (prog.mods.contains f.site.pkg))]

/-- 与 Rust 参考解释器对照时用的记录：措辞和函数名取 Rust 的写法。
规范说这些字段不参与故障比较，所以只在逐帧对照的辅助输出里使用。 -/
def displayRecord (prog : Program) (frameNo : Nat) (f : Fault) : Json :=
  let base := record prog frameNo f
  let text := match f.message with
    | "stale position" | "absent position" | "stale parent position" | "stale root"
    | "absent component" | "dead entity" => "读写的位置不存在"
    | "overflow" => "整数越界"
    | "divide-zero" => "整数除以零"
    | "abandoned" => "这一帧迟迟不结束，外壳放弃了它"
    | "overlapping-inout" => "同一次调用的两个可写实参指向了同一个位置"
    | "fuel-exhausted" => "模组的代码用完了这一帧的燃料"
    | "out-of-bounds" => "数组下标越界"
    | "missing-key" => "映射的键不存在"
    | other => other
  -- Rust 的 `function` 字段只写声明名（派生身份写成 `#derived{…}`），不加包名。
  base.setObjVal! "message" (toJson text) |>.setObjVal! "function" (toJson (Id.displayName f.owner))

private def dumpInput : Nat → Val → Check Json
  | 0, _ => throw "输入嵌套过深"
  | fuel+1, value => do
    let tag ← tagOf value
    let data := view [.arm tag] value
    match tag with
    | "null" => return .null
    | "bool" => return toJson ((← scalar data) == 1)
    | "number" => return .num ⟨← intOf (view [.field "mantissa"] data),← scalar (view [.field "exponent"] data)⟩
    | "text" => return toJson (← textOf data)
    | "array" => return toJson (← (← itemsOf data).mapM (dumpInput fuel))
    | "object" =>
      let names := data.filterMap fun (path,_) => match path with | [.field name] => some name | _ => none
      return Json.mkObj (← names.mapM fun name => do return (name,← dumpInput fuel (view [.field name] data)))
    | _ => throw "未知输入种类"

def dumpValue (ds : List Decl) : Nat → Ty → Val → Check Json
  | 0, _, _ => throw "快照值嵌套过深"
  | depth+1, ty, value => do
    let dump := dumpValue ds depth
    if let some width := floatWidth ty then
      let number := width.fromBits (← scalar value)
      if !number.isFinite || number == 0 then return toJson (0 : Nat)
      return writeBinaryFloat width number
    if ty == .prim "fix" then return ← writeFixed (← intOf value)
    if let some types := tupleFields ty then
      return toJson (← (types.zip (← itemsOf value)).mapM fun (t,v) => dump t v)
    match ty with
    | .named key =>
      let decl ← lookup ds key
      if decl.kind == .variant then
        let tag ← tagOf value
        let member ← need (decl.members.find? (·.name == tag)) "未知变体"
        let args ← if member.ty == unitTy then pure [] else pure [← dump member.ty (view [.arm tag] value)]
        return Json.mkObj [(tag,toJson args)]
      return Json.mkObj (← decl.members.mapM fun member => do return (member.name,← dump member.ty (view [.field member.name] value)))
    | .app (.prim "optional") element =>
      if (← tagOf value) == "none" then return .null else dump element (view [.arm "some"] value)
    | .app (.prim "array") element | .app (.prim "set") element => return toJson (← (← itemsOf value).mapM (dump element))
    | .app (.app (.prim "fixedArray") element) _ => return toJson (← (← itemsOf value).mapM (dump element))
    | .app (.prim "Id") (.named _) => return toJson (← textOf value)
    | .app (.app (.prim "map") key) element | .app (.app (.prim "orderedMap") key) element =>
      let entries ← (mapRows value).mapM fun (_,item) => do
        return (← scalar (view [.field "order"] item), (← dump key (view [.field "key"] item),← dump element (view [.field "value"] item)))
      return toJson ((entries.mergeSort (fun a b => a.1 <= b.1)).map Prod.snd)
    | .prim "unit" => return .null
    | .prim "input" => dumpInput (value.length+1) value
    | .prim "text" => return toJson (← textOf value)
    | .prim "bool" => return toJson ((← scalar value) != 0)
    | .prim "entity" | .prim "cursor" => return toJson (← scalar value)
    -- 函数值按规范的存储形式写：目标身份加捕获记录（规范 89 行）。
    | .fn _ _ _ => dumpFn value
    | _ => return toJson (← intOf value)
where
  /-- 函数值按规范的存储形式写：目标身份加捕获记录（规范 89 行）。
  类型实参非空时，照 Rust 的 `Id::function_target` 在目标对象里再加 `path`：
  `{"target":{派生身份,"path":[{"types":[…]}]},"captures":{…}}`。
  规范 89 行只写了 `target`+`captures`，`path`/`types` 是跟随 Rust 参考机的形状（写进报告）。 -/
  dumpFn (value : Val) : Check Json := do
    let captures ← ((← itemsOf (view [.field "captures"] value)).zipIdx).mapM fun (item,index) =>
      return (s!"capture{index}", ← dumpShape 8 item)
    let target : Id := {
      pkg := ← textOf (view [.field "target"] value)
      name := ← textOf (view [.field "name"] value)
      derived := ← itemsOf (view [.field "derived"] value) >>= fun items => items.mapM textOf }
    -- 形成函数值时的类型实参；旧值没有这个字段时当作空表（不输出 `path`）。
    let typeArgs ← match header value [.field "types"] with
      | some _ => (← itemsOf (view [.field "types"] value)).mapM fun item => do
          let parsed ← Json.parse (← textOf item)
          fromJson? (α := Ty) parsed
      | none => pure []
    let targetJson := if typeArgs.isEmpty then toJson target else
      (toJson target).setObjVal! "path" (toJson [Json.mkObj [("types",toJson typeArgs)]])
    return Json.mkObj [("target",targetJson),("captures",Json.mkObj captures)]
  /-- 捕获记录没有类型信息可用，按值本身的样子写出来。 -/
  dumpShape (fuel : Nat) (item : Val) : Check Json := do
    match fuel with
    | 0 => throw "函数值捕获嵌套过深"
    | fuel+1 =>
      match header item [] with
      | some (.basic _) => return toJson (← intOf item)
      | some (.sequence _) => return toJson (← (← itemsOf item).mapM (dumpShape fuel))
      | some (.variant tag) =>
        let payload := view [.arm tag] item
        if (← tagOf payload) == "unit" then return toJson tag
        return Json.mkObj [(tag,← dumpShape fuel payload)]
      | _ =>
        let names := (item.map Prod.fst).filterMap fun path => match path with
          | [.field name] => some name | _ => none
        return Json.mkObj (← names.mapM fun name => do return (name,← dumpShape fuel (view [.field name] item)))

/-- 快照。`message`/`function` 等显示字段按 Rust 措辞给出，逐帧对照因此能直接比较整份 JSON；
规范说故障比较只取 `kind,frame,segment,semanticSite`，这些字段不参与判定。 -/
def snapshot (prog : Program) (s : Session) : Check Json := do
  let fault := s.fault.map (record prog s.world.frame)
  let dump := fun ty (v : Val) => dumpValue prog.ds (v.length+1) ty v
  let readRoot := fun root => do return (← need (s.world.machines root) "快照根不存在").value
  let display := fun id v => do dump (← lookup prog.ds id).api.result v
  let resources ← s.world.resources.mapM fun (id,root) => do return (id.name,← display id (← readRoot root))
  let entities ← s.world.entities.mapM fun ent => do
    let components ← (s.world.components.filter (·.1.1 == ent)).mapM fun ((_,id),root) => do return (id.name,← dump (.named id) (← readRoot root))
    return Json.mkObj (("id",toJson ent)::components)
  let registries ← s.world.registries.mapM fun (id,entries) => do
    return (id.name, Json.mkObj (← entries.mapM fun (key,v) => do return (key,← display id v)))
  let events ← (s.published.map Prod.snd ++ s.setupEvents).mapM fun event => do
    return Json.mkObj [("type",toJson event.type.name),("data",← dump (.named event.type) event.data)]
  return Json.mkObj [("frame",toJson s.world.frame),("fault",toJson fault),("resources",Json.mkObj resources),
    ("entities",toJson entities),("registries",Json.mkObj registries),("events",toJson events),
    ("overlay",.arr #[]),("viewErrors",toJson (s.viewErrors.map (record prog (s.world.frame-1)))),("log",toJson s.world.log),
    ("output",toJson s.world.output),("tasks",toJson (s.sleeping.length+s.ready.length)),("mods",toJson prog.mods)]

end Faux.Core
