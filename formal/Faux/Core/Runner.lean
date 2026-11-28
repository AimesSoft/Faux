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

def Fault.kind (f : Fault) := match f.message with
  | "stale position" | "absent position" | "stale parent position" | "stale root" | "absent component" | "dead entity" => "InvalidLocation"
  | "overflow" => "Overflow" | "divide-zero" => "DivideZero" | "abandoned" => "Abandoned"
  | "overlapping-inout" => "Overlap" | "fuel-exhausted" => "FuelExhausted" | _ => "Internal"

def Derivation.encode : Derivation → Json
  | .layer patch index => Json.mkObj [("patch",toJson patch),("layer",toJson index)]
  | .instanceArgs types => Json.mkObj [("types",toJson types)]

def record (prog : Program) (frameNo : Nat) (f : Fault) := Json.mkObj [("message",toJson f.message),("module",toJson f.site.pkg),
    ("kind",toJson f.kind),("segment",toJson f.segment),("semanticSite",Json.mkObj [("decl",toJson f.owner),
      ("key",toJson f.key),("path",toJson (f.derivation.map Derivation.encode)),("operation",toJson f.operation)]),
    ("file",toJson f.site.file),("line",toJson f.site.line),("col",toJson f.site.column),
    ("function",toJson f.owner.name),("frame",toJson frameNo),("isMod",toJson (prog.mods.contains f.site.pkg))]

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
    | _ => return toJson (← intOf value)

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
