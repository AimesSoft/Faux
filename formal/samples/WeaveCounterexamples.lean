import Faux.Core.WeaveCheck

open Faux.Core

private def load (base mod : String) : IO (List Artifact) :=
  ["samples/" ++ base ++ "/base.json", "samples/" ++ mod ++ "/mod.json"].mapM fun path => do
    IO.ofExcept (decode (← IO.FS.readFile (System.FilePath.mk path)))

private def rejected (base mod expected : String) : IO Unit := do
  match checkedWeave (← load base mod) with
  | .ok _ => throw (IO.userError (mod ++ "：组合检查误收"))
  | .error message => unless message == expected do throw (IO.userError (mod ++ "：" ++ message))

def main : IO Unit := do
  rejected "around" "weave-args" "patch interface mod::changeArgs"
  rejected "weave-shadow" "weave-shadow" "patch interface mod::replace_f"
  rejected "variant" "weave-case" "找不到模式变体"
  rejected "weave-overflow" "weave-overflow" "常量调整失败：mod::increment：overflow"
  let [base,mod] ← load "weave-overflow" "weave-overflow" | throw (IO.userError "缺少溢出样例")
  let [add] := mod.patches | throw (IO.userError "缺少调整补丁")
  let cap := {add with id.name := "cap", advice := .atMost 9, after := [add.id]}
  let artifacts := [base,{mod with patches := [add,cap]}]
  let program ← IO.ofExcept (checkedWeave artifacts)
  let code ← IO.ofExcept (prepare program (artifacts.flatMap Artifact.patches) (fun _ => true))
  unless code.constants.lookup add.target.decl == some (intVal 9) do
    throw (IO.userError "未按合并后的常量检查上下界")
  IO.println "四项组合检查拒绝与合并限幅通过"
