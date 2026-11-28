import Faux.Core.Runner
import Faux.Core.Verify

open Lean Faux.Core

private def readChecked (path : String) (parse : String → Except String α) : IO α := do
  IO.ofExcept ((parse (← IO.FS.readFile path)).mapError (fun e => path ++ ": " ++ e))

def main (args : List String) : IO Unit := do
  if let ["lineage",prior,later] := args then
    let step ← IO.ofExcept (inferRevision (← readChecked prior decode) (← readChecked later decode))
    IO.println (toJson step).compress
    return
  let scriptFile::base::mods := args | throw (IO.userError "usage: lake exe fauxcore SCRIPT BASE [MOD ...]")
  let script : Script ← readChecked scriptFile (fun text => Json.parse text >>= fromJson?)
  let artifacts ← (base::mods).mapM fun path => readChecked path decode
  for a in artifacts do
    unless (decode (encode a)).toOption == some a do throw (IO.userError ("codec mismatch: " ++ a.pkg))
  let shapes ← IO.ofExcept (linkShapes artifacts)
  let mut session ← IO.ofExcept (initial artifacts shapes script.depth script.budget)
  let prog ← IO.ofExcept (checkedWeave artifacts)
  let executable ← IO.ofExcept (prepare prog (artifacts.flatMap Artifact.patches) (fun _ => true))
  let systems ← IO.ofExcept (systemOrder prog)
  let (view,sim) := systems.partition fun sys => artifacts.any fun a => a.pkg == sys.id.pkg && a.domain == .view
  for index in [0:script.frames] do
    session := postCommit executable view script (frame executable sim script (← IO.ofExcept ((script.inputs[index]?.getD []).mapM fun raw => inputVal (raw.compress.length+1) raw)) session)
    IO.println (← IO.ofExcept (snapshot prog session)).compress
    if session.fault.isSome then break
