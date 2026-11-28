import Front.Lex
import Faux.Core.Artifact

namespace Front
open Faux.Core

structure Cursor where
  rest : List Token
  endPos : Pos

abbrev Parser := StateT Cursor (Except Issue)

def peek : Parser Token := do
  let state ← get
  return state.rest.headD ⟨.eof,"",state.endPos⟩

def pop : Parser Token := do
  let tok ← peek
  modify fun state => { state with rest := state.rest.drop 1 }
  return tok

def failAt (rule msg : String) : Parser α := do throw ⟨(← peek).pos, rule, msg⟩
def gap (msg : String) : Parser α := failAt "unsupported" msg

def has (s : String) : Parser Bool := do
  let tok ← peek
  return (tok.tag == .sym || tok.tag == .word) && tok.text == s

def takeIf (s : String) : Parser Bool := do
  if ← has s then discard pop; return true
  return false

def need (s : String) : Parser Unit := do
  unless ← takeIf s do failAt "syntax" s!"需要 `{s}`"

def ident : Parser Token := do
  unless (← peek).tag == .word do failAt "syntax" "需要名字"
  pop

def lines : Parser Unit := modify fun state =>
  { state with rest := state.rest.dropWhile (·.tag == .newline) }

def path : Parser String := do
  let mut s := (← ident).text
  for _ in [: (← get).rest.length] do
    unless ← takeIf "." do break
    s := s ++ "." ++ (← ident).text
  return s

def items (close : String) (item : Parser α) : Parser (List α) := do
  lines
  let mut out := #[]
  for _ in [: (← get).rest.length+1] do
    if ← takeIf close then return out.toList
    out := out.push (← item)
    if ← takeIf close then return out.toList
    unless ← takeIf "," do
      unless (← peek).tag == .newline do failAt "syntax" "各项之间需要逗号或换行"
    lines
  failAt "syntax" s!"需要 `{close}`"

def typeExpr (pkg : String) (vars : List String) : Nat → Parser Ty
  | 0 => failAt "syntax" "缺少类型"
  | fuel+1 => do
    let recur := typeExpr pkg vars fuel
    let mut ty ← if ← has "[" then do
        discard pop
        let item ← recur
        if ← takeIf ";" then
          let size ← pop
          unless size.tag == .num && size.text.toNat?.isSome do failAt "syntax" "数组长度需要非负整数"
          need "]"
          return .app (.app (.prim "fixedArray") item) (.prim size.text)
        need "]"
        pure (.app (.prim "array") item)
      else if ← has "(" then do
        discard pop
        let args ← items ")" recur
        pure (args.foldl Ty.app (.prim "tuple"))
      else do
        let name ← path
        let simple := ["i8","i16","i32","i64","u8","u16","u32","u64","f32","f64","fix","bool","unit","Wrap","Sat","Id"]
        let aliases := [("Text","text"),("Entity","entity"),("Map","map"),("OrderedMap","orderedMap"),("Set","set")]
        let head := if vars.contains name then Ty.var name else if simple.contains name then Ty.prim name
          else if let some prim := aliases.lookup name then Ty.prim prim else Ty.named ⟨pkg,name⟩
        if ← takeIf "<" then pure ((← items ">" recur).foldl Ty.app head) else pure head
    for _ in [: (← get).rest.length] do
      unless ← takeIf "?" do break
      ty := .app (.prim "optional") ty
    return ty

structure Param where
  name : Token
  ty : Ty
  mode : Mode
  initial : Option (List Token)

inductive ImportSpec where
  | path (name : String)
  | all (pkg : String)
  | selected (pkg : String) (names : List Token)

structure OrderRef where
  target : Token
  before : Bool
  optional : Bool

inductive ExtensionMember where
  | field (name : Token) (ty : Ty) (init : Option (List Token))
  | variant (name : Token) (payload : List (Option Token × Ty)) (fallback : Option (List Token))

structure Extension where
  target : Token
  members : List ExtensionMember

inductive MatchPattern where
  | atom (token : Token)
  | variant (owner tag : Token) (payload : List MatchPattern)
  | tuple (start : Token) (items : List MatchPattern)

def MatchPattern.atPos : MatchPattern → Pos
  | .atom token | .variant token .. | .tuple token _ => token.pos

def patternP : Nat → Parser MatchPattern
  | 0 => failAt "syntax" "缺少模式"
  | fuel+1 => do
    let token ← peek
    let result ← if ← takeIf "(" then do
        let elems ← items ")" (patternP fuel)
        if let [single] := elems then pure single else pure (.tuple token elems)
      else if token.tag == .num || token.tag == .str then do discard pop; pure (.atom token)
      else do
        let owner ← ident
        if ← takeIf "." then
          let tag ← ident
          let payload ← if ← takeIf "(" then items ")" (patternP fuel) else pure []
          pure (.variant owner tag payload)
        else pure (.atom owner)
    return result

structure Advice where
  op : Token
  binders : List Token
  body : List Token
  pattern : Option MatchPattern := none
  patternLength : Nat := 0
  result : Option (Pos × Ty) := none

structure Adjustment where
  matchTarget : Option Token := none
  callTarget : Option (Token × Option Nat) := none
  name : Token
  target : Token
  label : Option Token
  initSlot : Bool
  amounts : List (Token × List Token)
  advice : List Advice
  condition : Option (List Token)
  orders : List OrderRef

structure Signature where
  name : Token
  start : Pos := ⟨1,1⟩
  kind : Kind
  vars : List String := []
  params : List Param := []
  result : Ty := .prim "unit"
  fields : List (Token × Ty) := []
  fieldDefaults : List (String × List Token) := []
  variants : List (Token × List Ty) := []
  addedVariants : List (Token × List Ty) := []
  isExternal : Bool := false
  noSuspend : Bool := false
  pureSource : Bool := false
  isEvent : Bool := false
  body : Option (List Token) := none
  initial : Option (List Token) := none
  entry : Option (Token × Token) := none
  stage : Option Token := none
  orders : List OrderRef := []
  dataStage : Bool := false
  allowReturn : Bool := true
  owner : String := ""
  deriving Inhabited

structure Module where
  sourceFile : String := ""
  tokenCount : Nat := 0
  inGenerator : Bool := false
  inCleanup : Bool := false
  returnTarget : Option Ty := none
  returnAllowed : Bool := true
  loopActive : Bool := false
  sharedSources : List (String × Pos) := []
  pkg : String
  domain : Domain
  decls : List Signature
  imports : List (Token × ImportSpec) := []
  visible : List (String × Signature) := []
  registryKeys : List (Faux.Core.Id × String) := []
  extensions : List Extension := []
  adjustments : List Adjustment := []

private def importSpec : Parser ImportSpec := do
  let mut pkgPath := (← ident).text
  for _ in [: (← get).rest.length] do
    unless ← takeIf "." do break
    if ← takeIf "*" then return .all pkgPath
    if ← takeIf "{" then return .selected pkgPath (← items "}" ident)
    pkgPath := pkgPath ++ "." ++ (← ident).text
  return .path pkgPath

private def orderRefs : Parser (List OrderRef) := do
  let mut refs := #[]
  for _ in [: (← get).rest.length] do
    let before ← takeIf "before"
    unless before || (← takeIf "after") do break
    for _ in [: (← get).rest.length] do
      let optional ← takeIf "optional"
      let first ← peek
      refs := refs.push ⟨{first with text := ← path},before,optional⟩
      unless ← takeIf "," do break
      lines
  return refs.toList

private def untilListEnd (close : String) : Parser (List Token) := do
    let mut stack : List String := []
    let mut tokens := #[]
    for _ in [: (← get).rest.length] do
      let tok ← peek
      if tok.tag == .eof then break
      if stack.isEmpty && ((← has ",") || (← has close) || tok.tag == .newline) then break
      if tok.tag == .sym then
        if let some close := [("(",")"),("[","]"),("{","}")].lookup tok.text then stack := close :: stack
        else if [")","]","}"].contains tok.text then
          unless stack.head? == some tok.text do failAt "syntax" "默认表达式的括号不配对"
          stack := stack.drop 1
      tokens := tokens.push (← pop)
    if tokens.isEmpty then failAt "syntax" "缺少默认值"
    return tokens.toList

private def expressionTokens (readExpr : Parser Unit) : Parser (List Token) := do
  let start := (← get).rest
  readExpr
  return start.take (start.length - (← get).rest.length)

private def optionalInitial (readExpr : Parser Unit) : Parser (Option (List Token)) := do
  if ← takeIf "=" then return some (← expressionTokens readExpr)
  return none

private def param (pkg : String) (vars : List String) (readExpr : Parser Unit) : Parser Param := do
  let name ← ident
  need ":"
  let mode ← if ← takeIf "ref" then pure Mode.ref else if ← takeIf "inout" then pure Mode.inout
    else if ← takeIf "own" then pure Mode.own else pure Mode.val
  let ty ← typeExpr pkg vars (← get).rest.length
  return ⟨name,ty,mode,← optionalInitial readExpr⟩

private def bodyTokens : Parser (List Token) := do
  need "{"
  let mut depth := 0
  let mut out := #[]
  for _ in [: (← get).rest.length] do
    if ← has "}" then
      if depth == 0 then return (out.push (← pop)).toList
      depth := depth-1
    else if ← has "{" then depth := depth+1
    if (← peek).tag == .eof then return (out.push (← peek)).toList
    out := out.push (← pop)
  failAt "syntax" "函数体缺少右花括号"

private def declarationInitial : Parser (List Token) := do
  let mut depth := 0
  let mut tokens := #[]
  for _ in [: (← get).rest.length] do
    let token ← peek
    if token.tag == .eof || (depth == 0 && (token.tag == .newline || (← has ";"))) then break
    if token.tag == .sym then
      if ["(","[","{"].contains token.text then depth := depth + 1
      else if [")","]","}"].contains token.text then depth := depth - 1
    tokens := tokens.push (← pop)
  return tokens.toList

private def extension (pkg : String) (readExpr : Parser Unit) : Parser Extension := do
  let first ← peek
  let target := {first with text := ← path}
  need "{"
  let members ← items "}" do
    let name ← ident
    if ← takeIf ":" then
      let ty ← typeExpr pkg [] (← get).rest.length
      pure (.field name ty (← optionalInitial readExpr))
    else
      let payload ← if ← takeIf "(" then items ")" (do
          let named ← if (← get).rest[1]?.any (fun token => token.tag == .sym && token.text == ":") then do
              let name ← ident
              need ":"
              pure (some name)
            else pure none
          let ty ← typeExpr pkg [] (← get).rest.length
          pure (named,ty)) else pure []
      let saved ← get
      lines
      let fallback ← if ← takeIf "else" then pure (some (← expressionTokens readExpr)) else do
        set saved
        pure none
      pure (.variant name payload fallback)
  return {target,members}

private def adviceSeparator : Parser Unit := do
  if ← has "}" then return
  unless ← takeIf "," do
    unless (← peek).tag == .newline do failAt "syntax" "补丁各项之间需要逗号或换行"
  lines

private def adjustment (pkg : String) (readExpr : Parser Unit) : Parser Adjustment := do
  let name ← ident
  let condition ← if ← takeIf "when" then pure (some (← expressionTokens readExpr)) else pure none
  need "on"
  let first ← peek
  let target := {first with text := ← path}
  let mut initSlot := false
  let mut callTarget := none
  let mut matchTarget := none
  let label ← if ← takeIf "at" then do
      if ← takeIf "match" then
        let token ← peek
        matchTarget := some {token with text := ← path}
        pure none
      else if ← takeIf "call" then
        let token ← peek
        let callee := {token with text := ← path}
        let index ← if ← takeIf "[" then do
            let number ← pop
            let some value := number.text.toNat? | failAt "syntax" "调用序号必须是整数"
            need "]"
            pure (some value)
          else pure none
        callTarget := some (callee,index)
        pure none
      else if ← takeIf "init" then
        initSlot := true
        pure (some (← ident))
      else
        if ← takeIf "expr" then need "#"
        else if ← takeIf "#" then pure ()
        else if ["call","match","stmt"].contains (← peek).text then gap "尚未检查此补丁选择器"
        else failAt "syntax" "不认识的补丁选择器"
        pure (some (← ident))
    else pure none
  need "{"
  lines
  let mut amounts := #[]
  let mut advice := #[]
  let mut orders := []
  for _ in [: (← get).rest.length+1] do
    if ← takeIf "}" then
      if amounts.isEmpty && advice.isEmpty then failAt "syntax" "补丁没有通知"
      return {name,target,label,callTarget,matchTarget,initSlot,condition,orders,amounts := amounts.toList,advice := advice.toList}
    let op ← peek
    if ← takeIf "case" then
      let start := (← get).rest.length
      let pattern ← patternP start
      let count := start - (← get).rest.length
      advice := advice.push {op,binders := [],body := ← bodyTokens,pattern := some pattern,patternLength := count}
      adviceSeparator
      continue
    if ← takeIf "order" then
      let refs ← orderRefs
      if refs.isEmpty then failAt "syntax" "先后约束需要 before 或 after"
      orders := orders ++ refs
      adviceSeparator
      continue
    if ["around","before","after","replace","map"].contains op.text then
      discard pop
      let binders ← if ← has "(" then do
          if op.text == "before" then failAt "syntax" "前置通知不收参数"
          discard pop
          items ")" ident
        else if op.text == "map" then failAt "syntax" "map 需要结果参数"
        else pure []
      let result ← if op.text == "around" && (← takeIf "->") then do
          let pos := (← peek).pos
          pure (some (pos, ← typeExpr pkg [] (← get).rest.length))
        else pure none
      advice := advice.push {op,binders,body := ← bodyTokens,result}
      adviceSeparator
      continue
    unless op.tag == .word do failAt "syntax" "需要通知名"
    unless ["add","scale","at_least","at_most"].contains op.text do gap "尚未检查此类补丁通知"
    discard pop
    let tokens ← expressionTokens readExpr
    amounts := amounts.push (op,tokens)
    adviceSeparator
  failAt "syntax" "补丁缺少右花括号"

private def declaration (pkg : String) (readExpr : Parser Unit) : Parser Signature := do
  let isExternal ← takeIf "extern"
  let unique ← takeIf "unique"
  let head ← peek
  if unique && !(← has "struct") then failAt "syntax" "unique 后需要 struct"
  if ← takeIf "const" then
    if isExternal then failAt "syntax" "常量不能是外部声明"
    let name ← ident
    need ":"
    let result ← typeExpr pkg [] (← get).rest.length
    need "="
    return {name, kind := .constant, result, initial := some (← declarationInitial)}
  if ← takeIf "registry" then
    if isExternal then failAt "syntax" "注册表不能是外部声明"
    let name ← ident
    need ":"
    return {name, kind := .registry, result := ← typeExpr pkg [] (← get).rest.length}
  if ← takeIf "define" then
    if isExternal then failAt "syntax" "登记不能是外部声明"
    let target ← peek
    let names := (← path).splitOn "."
    let key :: owner := names.reverse | failAt "syntax" "登记缺少目标"
    if owner.isEmpty then gap "尚未检查顶层动态登记键"
    let registry := {target with text := String.intercalate "." owner.reverse}
    need "="
    let name := {head with text := "$define." ++ registry.text ++ "." ++ key}
    return {name, kind := .entry, entry := some (registry,{target with text := key}), initial := some (← declarationInitial)}
  if ← takeIf "generate" then
    if isExternal then failAt "syntax" "生成器不能是外部声明"
    let name ← ident
    need "in"
    let stage ← peek
    let stage := {stage with text := ← path}
    let orders ← orderRefs
    return {name, kind := .generator, stage := some stage, orders, body := some (← bodyTokens)}
  if ← takeIf "enum" then
    if isExternal then failAt "syntax" "枚举不能是外部声明"
    let name ← ident
    need "{"
    let variants ← items "}" do
      let tag ← ident
      let payload ← if ← takeIf "(" then items ")" (do
          typeExpr pkg [] (← get).rest.length) else pure []
      return (tag,payload)
    return {name, kind := .variant, variants}
  if ["fn","task","action"].contains head.text then
    discard pop
    let first ← peek
    let name := {first with text := ← path}
    let vars ← if ← takeIf "<" then items ">" (do return (← ident).text) else pure []
    need "("
    let params ← items ")" (param pkg vars readExpr)
    let result ← if ← takeIf "->" then typeExpr pkg vars (← get).rest.length else pure (.prim "unit")
    let noSuspend ← takeIf "nosuspend"
    let pureSource ← takeIf "pure"
    if ← has "touches" then gap "尚未检查 touches 断言"
    let body ← if isExternal then pure none else some <$> bodyTokens
    let kind := if head.text == "task" then Kind.task else if head.text == "action" then .action else .function
    return {name, kind, vars, params, result, isExternal, noSuspend, pureSource, body}
  if ["struct","resource","component","event"].contains head.text then
    discard pop
    let name ← ident
    let mut entries := []
    if !isExternal then
      need "{"
      entries ← items "}" do
        let field ← ident
        need ":"
        let ty ← typeExpr pkg [] (← get).rest.length
        return ((field,ty), ← optionalInitial readExpr)
    let kind := if unique then Kind.uniqueRecord else if head.text == "resource" then .resource
      else if head.text == "component" then .component else .record
    let fieldDefaults := entries.filterMap fun ((field,_),initial) => initial.map fun tokens => (field.text,tokens)
    return {name, kind, fields := entries.map Prod.fst, fieldDefaults, isExternal, isEvent := head.text == "event"}
  if ← takeIf "system" then
    let name ← ident
    need "in"
    let stage ← peek
    let stage := {stage with text := ← path}
    let orders ← orderRefs
    return {name, kind := .system, stage := some stage, orders, body := some (← bodyTokens)}
  if (← has "phase") || (← has "stage") then
    discard pop
    if isExternal then failAt "syntax" "阶段不能是外部声明"
    let name ← ident
    return {name, kind := .stage, orders := ← orderRefs, dataStage := head.text == "stage"}
  if ["interface","linear"].contains head.text then gap s!"尚未检查 `{head.text}` 声明"
  failAt "syntax" s!"不认识的声明 `{head.text}`"

private def moduleP (readExpr : Parser Unit) (validate : String → Signature → Except Issue Unit) : Parser Module := do
  lines
  need "module"
  let pkg ← path
  need ":"
  let domainTok ← ident
  let some domain := [("sim",Domain.sim),("any",.any),("view",.view),("gpu",.gpu)].lookup domainTok.text
    | throw ⟨domainTok.pos,"domain","域必须是 sim、view、gpu 或 any"⟩
  let mut decls := #[]
  let mut imports := #[]
  let mut extensions := #[]
  let mut adjustments := #[]
  for _ in [: (← get).rest.length+1] do
    if (← peek).tag == .eof then
      return {
        pkg, domain, decls := decls.toList, imports := imports.toList
        extensions := extensions.toList, adjustments := adjustments.toList
      }
    unless (← peek).tag == .newline || (← takeIf ";") do failAt "syntax" "声明之间缺少分隔"
    lines
    if (← peek).tag != .eof then
      let tok ← peek
      if ← takeIf "use" then imports := imports.push (tok, ← importSpec)
      else if ← takeIf "extend" then extensions := extensions.push (← extension pkg readExpr)
      else if ← takeIf "patch" then adjustments := adjustments.push (← adjustment pkg readExpr)
      else
        let signature := { (← declaration pkg readExpr) with owner := pkg, start := tok.pos }
        if let .error issue := validate pkg signature then throw issue
        decls := decls.push signature
  failAt "syntax" "没有读到文件末尾"

def parse (source : String) (readExpr : Parser Unit) (validate : String → Signature → Except Issue Unit) : Except Issue Module := do
  let tokens ← lex source
  return { (← (moduleP readExpr validate).run ⟨tokens.toList, tokens.back!.pos⟩).1 with tokenCount := tokens.size }

end Front
