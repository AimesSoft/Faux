import Faux.Core.WeaveCheck

open Faux.Core

private def load (basePath modPath : System.FilePath) : IO (List Artifact × Program) := do
  let artifacts ← [basePath,modPath].mapM fun path => do
    IO.ofExcept (decode (← IO.FS.readFile path))
  let shapes ← IO.ofExcept (linkShapes artifacts)
  IO.ofExcept (verify artifacts shapes)
  return (artifacts,← IO.ofExcept (checkedWeave artifacts))

def main : IO Unit := do
  let (shadow,program) ← load "samples/weave-shadow/base.json" "samples/weave-shadow/mod.json"
  let [source] := shadow.flatMap Artifact.patches | throw (IO.userError "反例应只有一个通知")
  IO.ofExcept (checkLayerBody program.ds program.domains source)
  let some region := program.regions.lookup source.target | throw (IO.userError "反例没有织入区域")
  let [layer] := region.layers | throw (IO.userError "反例应只织入一层")
  match checkLayerBody program.ds program.domains layer with
  | .error "mod::replace_f/body: operand/result mismatch" => IO.println "织入层反例：补全参数遮蔽捕获槽"
  | _ => throw (IO.userError "未复现补全参数遮蔽捕获槽")
  let (extra,program) ← load "samples/variant/base.json" "samples/weave-case/mod.json"
  match prepare program (extra.flatMap Artifact.patches) (fun _ => true) with
  | .error "找不到模式变体" => IO.println "附加分支反例：组合检查通过，装载时找不到模式变体"
  | _ => throw (IO.userError "未复现组合检查漏查附加分支模式")
