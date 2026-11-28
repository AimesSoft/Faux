import Faux.Core.WeaveCheck

open Faux.Core

private def load (base mod : String) : IO (List Artifact) :=
  ["samples/" ++ base ++ "/base.json", "samples/" ++ mod ++ "/mod.json"].mapM fun path => do
    IO.ofExcept (decode (← IO.FS.readFile (System.FilePath.mk path)))

private def rejected (base mod expected : String) : IO Unit := do
  match checkedWeave (← load base mod) with
  | .ok _ => throw (IO.userError (mod ++ "：组合检查误收"))
  | .error message => unless message == expected do throw (IO.userError (mod ++ "：" ++ message))

private def adjusted (name : String) (initial : Lean.Json) (advice : List Advice) (expected : Option Faux.Val) : IO Unit := do
  let [base,mod] ← load "weave-overflow" "weave-overflow" | throw (IO.userError "缺少常量样例")
  let [seed] := mod.patches | throw (IO.userError "缺少调整样例")
  let ty := Ty.prim name
  let base := {base with decls := base.decls.map fun decl => {decl with api.result := ty, initial := some ⟨initial⟩}}
  let mod := {mod with imports := mod.imports.map fun item => {item with api.result := ty},
                       patches := advice.zipIdx.map fun (op,index) => {seed with api.result := ty, advice := op, id.name := toString index}}
  let artifacts ← IO.ofExcept ([base,mod].mapM (decode ∘ encode))
  match checkedWeave artifacts, expected with
  | .ok program, some wanted =>
    let code ← IO.ofExcept (prepare program (artifacts.flatMap Artifact.patches) (fun _ => true))
    unless code.constants.lookup seed.target.decl == some wanted do throw (IO.userError (name ++ " 调整结果不符"))
  | .error message, none => unless message == "常量调整失败：mod::0：overflow" do throw (IO.userError message)
  | _,_ => throw (IO.userError (name ++ " 调整未按预期接受或拒绝"))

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
  let decimal := fun (s : String) => IO.ofExcept (Lean.Json.parse s)
  let bits := fun (n : Nat) => Lean.Json.mkObj [("bits", Lean.toJson n)]
  adjusted "fix" 0 [.add (← decimal "-0.0000000001")] (some (intVal (-1)))
  adjusted "fix" 0 [.add (← decimal "0.00000000015"),.scale 2] (some (intVal 1))
  for (name,frac,bias) in [("f32",23,127),("f64",52,1023)] do
    let one := bias * 2^frac
    let halfUlp := bits ((bias-frac-1)*2^frac)
    adjusted name 1 [.add halfUlp] (some (Faux.basic one))
    adjusted name 1 [.add halfUlp,.add halfUlp] (some (Faux.basic (one+1)))
    adjusted name 1 [.add (bits ((2*bias+1)*2^frac))] none
    adjusted name 1 [.add (← decimal "1e400"),.atMost 1] none
    adjusted name (bits ((2*bias+1)*2^frac-1)) [.scale 2] none
  IO.println "精确调整的负数、单次舍入、非有限值与越界通过"
