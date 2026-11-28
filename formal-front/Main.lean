import Front.Effects

open Front

private def sources : List String → Except String (List (String × Bool))
  | [] => pure []
  | "--mod" :: file :: rest => do
    if file.startsWith "-" then throw "--mod 后需要文件"
    return (file,true) :: (← sources rest)
  | file :: rest => do
    if file.startsWith "-" then throw s!"不认识的选项 `{file}`"
    return (file,false) :: (← sources rest)

private def report (problems : Array (String × Issue)) : IO UInt32 := do
  let mut outcome := 0
  let mut seen := []
  for (path,issue) in problems do
    let key := (path,issue.pos,issue.rule)
    if seen.contains key then continue
    seen := key :: seen
    IO.eprintln s!"{path}:{issue.pos.line}:{issue.pos.col}: [{issue.rule}] {issue.msg}"
    outcome := max outcome (if issue.rule == "unsupported" then 3 else 1)
  if outcome == 0 then IO.println "接受"
  return outcome

def main (args : List String) : IO UInt32 := do
  let "check" :: paths := args | IO.eprintln "用法：fauxfront check 源文件… [--mod 文件]…"; return 2
  let .ok files := sources paths | IO.eprintln "源文件参数无效"; return 2
  if files.isEmpty then IO.eprintln "缺少源文件"; return 2
  let mut modules : Array (String × Module) := #[]
  let mut problems : Array (String × Issue) := #[]
  for (path,_) in files do
    match parse (← IO.FS.readFile path) (do discard <| expression ((← get).rest.length+1) 0) validateSyntax with
    | .error issue => problems := problems.push (path,issue)
    | .ok mod => modules := modules.push (path,mod)
  unless problems.isEmpty do return ← report problems
  let resolved := resolveModules (modules.toList.map Prod.snd)
  let mut shapes := []
  for (path,(mod,_)) in (modules.toList.map Prod.fst).zip resolved do
    for extension in mod.extensions do
      match checkExtension (mod.overlay shapes) extension with
      | .ok shape => shapes := shape :: shapes
      | .error issue => problems := problems.push (path,issue)
  let all := resolved.map (fun (mod,_) => mod.overlay shapes)
  for ((path,(mod,imports)),index) in ((modules.toList.map Prod.fst).zip resolved).zipIdx do
    let mod := mod.overlay shapes
    let prior := ((all.take index).filter (·.pkg == mod.pkg)).flatMap (·.decls)
    for issue in imports ++ orderIssues all mod ++ checkModule mod prior ++ constantEffectIssues all mod ++ checkAdjustments all mod do
      problems := problems.push (path,issue)
  report problems
