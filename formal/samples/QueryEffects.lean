import Faux.Core.RowEffects

open Lean Faux.Core Faux.Core.RowEffects

def main (paths : List String) : IO Unit := do
  let artifacts ← paths.mapM fun path => do IO.ofExcept (decode (← IO.FS.readFile (System.FilePath.mk path)))
  let decls := artifacts.flatMap Artifact.decls
  let sorted ← IO.ofExcept (topo Patch.id Patch.after (artifacts.flatMap Artifact.patches))
  let regions ← IO.ofExcept (weaveRegions decls sorted (fun _ => true))
  let prog : Loaded := {host := "", mods := [], ds := decls, regions, domains := []}
  for decl in prog.ds do
    if let some body := decl.body then
      for node in body.nodes.filter (isQuery ·.op) do
        let (accepted,reason) := match checkLoop prog decl.id body node with
          | .ok _ => (true, "") | .error message => (false,message)
        IO.println (Json.mkObj [("owner",toJson decl.id.label),("key",toJson node.key),
          ("batch",toJson accepted),("reason",toJson reason)]).compress
