import Front.Emit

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
  let command :: rest := args | IO.eprintln "用法：fauxfront check 源文件… 或 emit 源文件… -o 目录"; return 2
  unless ["check","emit"].contains command do IO.eprintln "需要 check 或 emit 子命令"; return 2
  let (paths,output) ← if command == "emit" then do
      let paths := rest.takeWhile (· != "-o")
      let ["-o",dir] := rest.drop paths.length | IO.eprintln "emit 需要在末尾指定 -o 目录"; return 2
      pure (paths,some dir)
    else pure (rest,none)
  let .ok files := sources paths | IO.eprintln "源文件参数无效"; return 2
  if files.isEmpty then IO.eprintln "缺少源文件"; return 2
  let mut modules : Array (String × Module) := #[]
  let mut problems : Array (String × Issue) := #[]
  for (path,_) in files do
    match parse (← IO.FS.readFile path) (do discard <| expression ((← get).rest.length+1) 0) validateSyntax with
    | .error issue => problems := problems.push (path,issue)
    | .ok mod => modules := modules.push (path,{mod with sourceFile := path})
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
  if !problems.isEmpty || output.isNone then return ← report problems
  let some dir := output | return 2
  match emitArtifacts all with
  | .error issue => report #[issue]
  | .ok artifacts =>
    let mut encoded := #[]
    for artifact in artifacts do
      match encodeFile artifact with
      | .error msg => IO.eprintln msg; return 1
      | .ok text => encoded := encoded.push (artifact.pkg ++ ".json",text)
    IO.FS.createDirAll dir
    for (name,text) in encoded do IO.FS.writeFile ((System.FilePath.mk dir) / name) text
    pure 0
