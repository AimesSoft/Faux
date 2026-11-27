import Faux.Core.Eval
import Faux.Core.Verify

namespace Faux.Core
open Lean

abbrev Job := Eval Json
structure Session where
  world : Work := {}
  sleeping : List Job := []
  published : List (Nat × EventValue) := []
  fault : Option Fault := none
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

structure Script where
  frames : Nat
  inputs : List (List Json) := []
  fuel : Nat := 5000000
  budget : Nat := 10000000
  depth : Nat := 1024
  deriving FromJson

def launch (prog : Program) (depth : Nat) (job : Launch) : Job := do
  let d ← checkedAt job.target default (lookup prog.ds job.target)
  let b ← checkedAt d.id default (need d.body "entry has no body")
  call prog (eval prog depth) d b job.args job.metered

def drain (prog : Program) (depth : Nat) (previous : List (Nat × EventValue)) : Nat → Nat → List Job → Session → Except Fault Session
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
  | .ok next => {next with world := ({next.world with frame := checkpoint.world.frame+1} : Work).commitRequests}

theorem fault_restores_checkpoint (checkpoint : Session) (f : Fault) :
    (commitOrStop checkpoint (.error f)).world = checkpoint.world ∧
    (commitOrStop checkpoint (.error f)).sleeping = checkpoint.sleeping := ⟨rfl,rfl⟩

def frame (prog : Program) (systems : List Decl) (s : Script) (inputs : List Json) (ck : Session) : Session := Id.run do
  if ck.fault.isSome then return ck
  let (due,waiting) := ck.world.timers.partition (·.1 <= ck.world.frame)
  let jobs := due.map (fun t => launch prog s.depth t.2) ++ systems.map (fun d => launch prog s.depth ⟨d.id,[],false⟩) ++ ck.sleeping
  let tx : Session := {world := {ck.world with fuel := s.fuel, budget := s.budget, timers := waiting, inputs := inputs}}
  return commitOrStop ck (drain prog s.depth ck.published (jobs.length+s.budget+1) 0 jobs tx)

def postCommit (prog : Program) (systems : List Decl) (script : Script) (s : Session) : Session := Id.run do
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
      let v ← initialValue prog.ds (prog.ds.length+v.compress.length+100) d.api.result v
      world := {world with resources := put world.resources d.id v}
    if d.kind == .registry then world := {world with registries := put world.registries d.id []}
  let stages ← topo Decl.id Decl.after (prog.ds.filter (·.kind == .stage))
  let gs := prog.ds.filter fun d => d.kind == .generator || d.kind == .entry
  require (gs.all fun g => stages.any (fun stage => g.stage == some stage.id)) "generator stage missing"
  let graph := stages.map fun d => (d.id,d.after)
  let patches := as.flatMap Artifact.patches
  let allBodies := bodies prog.ds patches
  let calls := allBodies.map fun (id,nodes) => (id,nodes.flatMap (fun n => n.op.refs) ++ (patches.filter (·.target.decl == id)).map Patch.id)
  let mut frozen : List (Id × Id × String × Json) := []
  for stage in stages do
    let generators ← topo Decl.id Decl.after (gs.filter (·.stage == some stage.id))
    let active := closure calls (generators.map Decl.id)
    let stagePatches := patches.filter (fun p => active.contains p.target.decl)
    let stageCode ← weaveCode prog stagePatches active.contains
    checkAdvice stageCode stagePatches
    let effects := effectsOf prog.ds stagePatches
    for g in generators do require (permits {} ((effects.lookup g.id).getD {})) ("impure generator: " ++ g.id.label)
    let ggraph := generators.map fun d => (d.id,d.after)
    let previous := closure graph stage.after
    let mut proposals : List (Id × Id × String × Json) := []
    for g in generators do
      let allowed := closure ggraph g.after
      let mut tables : List (Id × Env) := []
      for (_,reg,key,val) in frozen.filter (fun row => previous.contains row.1) ++ proposals.filter (fun row => allowed.contains row.1) do
        tables := put tables reg (put ((tables.lookup reg).getD []) key val)
      match launch stageCode depth ⟨g.id,[],false⟩ {world with registries := tables} with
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

def record (prog : Program) (frameNo : Nat) (f : Fault) := Json.mkObj [("message",toJson f.message),("module",toJson f.site.pkg),
    ("kind",toJson f.kind),("segment",toJson f.segment),("semanticSite",Json.mkObj [("decl",toJson f.owner),
      ("key",toJson f.key),("path",toJson f.derivation),("operation",toJson f.operation)]),
    ("file",toJson f.site.file),("line",toJson f.site.line),("col",toJson f.site.column),
    ("function",toJson f.owner.name),("frame",toJson frameNo),("isMod",toJson (f.site.pkg != prog.host))]

def dumpValue (ds : List Decl) : Nat → Ty → Json → Json
  | 0, _, value => value
  | depth+1, ty, value => Id.run do
    let dump := dumpValue ds depth
    if (floatWidth ty).isSome && value.getObj?.isOk then return toJson (0 : Nat)
    match ty with
    | .named key =>
      let some decl := (lookup ds key).toOption | return value
      if decl.kind == .variant then
        let some tag := (value.getObjValAs? String "tag").toOption | return value
        let args := ((value.getObjValAs? (List Json) "args").toOption).getD []
        let some member := decl.members.find? (·.name == tag) | return value
        return Json.mkObj [(tag,toJson (args.map (dump member.ty)))]
      return Json.mkObj (decl.members.filterMap fun member => (value.getObjVal? member.name).toOption.map fun v => (member.name,dump member.ty v))
    | .app (.prim "optional") element => return ((value.getObjVal? "some").toOption.map (dump element)).getD .null
    | .app (.prim "array") element => return toJson (((value.getArr?).toOption.getD #[]).map (dump element))
    | .app (.app (.prim "map") key) element =>
      let entries := ((fromJson? (α := List (Json × Json)) value).toOption).getD []
      return toJson (entries.map fun (k,v) => (dump key k,dump element v))
    | _ => return value

def snapshot (prog : Program) (s : Session) : Json :=
  let fault := s.fault.map (record prog s.world.frame)
  let display := fun id v => ((lookup prog.ds id).toOption.map fun d => dumpValue prog.ds (v.compress.length+1) d.api.result v).getD v
  Json.mkObj [("frame",toJson s.world.frame),("fault",toJson fault),("resources",Json.mkObj (s.world.resources.map fun (id,v) => (id.name,display id v))),
    ("entities",toJson (s.world.entities.map fun ent => Json.mkObj (("id",toJson ent)::(s.world.components.filterMap fun ((entity,id),(_,val)) => if entity == ent then some (id.name,dumpValue prog.ds (val.compress.length+1) (.named id) val) else none)))),("registries",Json.mkObj (s.world.registries.map fun (id,entries) => (id.name,Json.mkObj (entries.map fun (key,v) => (key,display id v))))),
    ("events",toJson (s.published.map fun (_,event) => Json.mkObj [("type",toJson event.type.name),
      ("data",dumpValue prog.ds (event.data.compress.length+1) (.named event.type) event.data)])),
    ("overlay",.arr #[]),("viewErrors",toJson (s.viewErrors.map (record prog (s.world.frame-1)))),("log",toJson s.world.log),
    ("output",toJson s.world.output),("tasks",toJson s.sleeping.length),("mods",toJson prog.mods)]

end Faux.Core
