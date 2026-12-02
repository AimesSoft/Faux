import Faux.Core.Runner
import Faux.Core.Verify

open Lean Faux.Core

private def readChecked (path : String) (parse : String → Except String α) : IO α := do
  IO.ofExcept ((parse (← IO.FS.readFile path)).mapError (fun e => path ++ ": " ++ e))

private structure Running where
  code : Loaded
  sim : List Decl
  view : List Decl
  session : Session

private def boot (script : Script) (paths : List String) : IO Running := do
  let artifacts ← paths.mapM fun path => readChecked path decode
  for (path,artifact) in paths.zip artifacts do
    let ok ← IO.ofExcept ((roundtrips (← IO.FS.readFile path)).mapError (fun e => path ++ ": " ++ e))
    unless ok do
      throw (IO.userError ("制品编解码往返不一致：" ++ artifact.pkg))
  let shapes ← IO.ofExcept (linkShapes artifacts)
  let prog ← IO.ofExcept (checkedWeave artifacts)
  let code ← IO.ofExcept (prepare prog (artifacts.flatMap Artifact.patches) (fun _ => true))
  let systems ← IO.ofExcept (systemOrder prog)
  let (view,sim) := systems.partition fun sys => prog.domains.lookup sys.id.pkg == some .view
  let session ← IO.ofExcept (initial artifacts shapes script.depth script.budget)
  return ⟨code,sim,view,session⟩

private def inputsAt (code : Loaded) (script : Script) (index : Nat) : IO (List Faux.Val × List (Id × Faux.Val)) := do
  let raw := script.inputs[index]?.getD []
  let legacy ← IO.ofExcept (raw.mapM fun input => inputVal (input.compress.length+1) input)
  let inputTypes := ((bodies code.ds []).flatMap fun (_,nodes) => nodes.filterMap fun node =>
    match node.op with | .openCursor (.inputs id) => some id | _ => none).eraseDups
  let declared := ((script.typedInputs.getD [])[index]?.getD []).map fun input =>
    ((code.ds.find? fun decl => [Kind.record,.variant].contains decl.kind &&
      (decl.id.name == input.type || decl.id.pkg ++ "." ++ decl.id.name == input.type)).map Decl.id,input.value)
  let inferred ← if raw.isEmpty || inputTypes.isEmpty then pure [] else
    match inputTypes with
    | [id] => pure (raw.map (some id,·))
    | _ => throw (IO.userError "有多个输入类型，请在 typedInputs 中指定类型")
  let mut typed := []
  for (id,value) in declared ++ inferred do
    let result := do
      let id ← need id "输入类型不存在"
      return (id,← decodeInput code.ds (value.compress.length+1) (.named id) value)
    match result with
    | .ok item => typed := typed ++ [item]
    | .error message => IO.eprintln ("输入被拒绝：" ++ message)
  return (legacy,typed)

def main (args : List String) : IO Unit := do
  if let ["lineage",prior,later] := args then
    let step ← IO.ofExcept (inferRevision (← readChecked prior decode) (← readChecked later decode))
    IO.println (toJson step).compress
    return
  let scriptFile::base::mods := args | throw (IO.userError "用法：fauxcore SCRIPT BASE [MOD ...]")
  let script : Script ← readChecked scriptFile (fun text => Json.parse text >>= fromJson?)
  let mut running ← boot script (base::mods)
  if let some name := script.setup then
    running := {running with session := ← IO.ofExcept (setupCall running.code script name running.session)}
  let display := fun (run : Running) => do IO.println (← IO.ofExcept (snapshot run.code.toProgram run.session)).compress
  let step := fun (run : Running) inputs typed =>
    {run with session := postCommit run.code run.view script (frame run.code run.sim script inputs run.session typed)}
  if script.frames == 0 then display running
  for index in [0:script.frames] do
    let (inputs,typed) ← inputsAt running.code script index
    running := step running inputs typed
    display running
    if running.session.fault.isSome then break
  for operation in script.control.getD [] do
    match operation with
    | .snapshot => display running
    | .retry =>
      if running.session.fault.isSome then
        let (inputs,typed) := running.session.failedInputs
        running := step {running with session := {running.session with fault := none}} inputs typed
      display running
    | .load paths =>
      let candidate : Except IO.Error Running ← try pure (.ok (← boot script paths)) catch error => pure (.error error)
      match candidate with
      | .ok loaded => running := loaded; display running
      | .error error => IO.eprintln ("新会话加载失败：" ++ error.toString)
