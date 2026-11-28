import Front.Parse

namespace Front
open Faux.Core

inductive Term where
  | registration (registry : Token) (key value : Term)
  | ifAlias (name : Token) (probe yes : Term) (no : Option Term)
  | assignmentBlock (op : Token) (place value : Term)
  | labelled (label : Token) (value : Term)
  | valueBlock (start : Token) (value : Option Term)
  | escapeBlock (op : Token) (value : Option Term)
  | atom (token : Token)
  | project (base : Term) (field : Token)
  | binary (op : Token) (left right : Term)
  | negative (op : Token) (value : Term)
  | call (name : Token) (args : List Term)
  | memberCall (base : Term) (member : Token) (args : List Term)
  | borrow (mode : Token) (place : Term)
  | record (name : Token) (fields : List (Token × Term))
  | choose (start : Token) (subject : Term) (arms : List (MatchPattern × Term))
  | aggregate (start : Token) (tuple : Bool) (elements : List Term)
  | index (start : Token) (base key : Term)
  | optional (mark : Token) (base : Term)
  | marked (label : Token) (inner : Term)
  deriving Inhabited

def Term.atPos : Term → Pos
  | .registration registry .. => registry.pos
  | .ifAlias name .. => name.pos
  | .assignmentBlock op .. => op.pos
  | .labelled label _ => label.pos
  | .valueBlock start _ | .escapeBlock start _ => start.pos
  | .atom token | .project _ token | .binary token .. | .negative token _
  | .call token _ | .borrow token _ | .record token _ | .choose token ..
  | .aggregate token .. | .index token .. | .optional token _ | .memberCall _ token _ | .marked token _ => token.pos

private def precedence (op : String) :=
  ([(["or"],1),(["and"],2),(["==","!="],3),(["<",">","<=",">="],4),
    (["??"],5),([".."],6),(["+","-"],7),(["*","/","%"],8),(["<<",">>"],9)].find? fun entry => entry.1.contains op).map Prod.snd

private def callArg (expr : Parser Term) : Parser Term := do
  let label ← if (← get).rest[1]?.any (fun tok => tok.tag == .sym && tok.text == ":") then do
      let label ← ident
      need ":"
      pure (some label)
    else pure none
  let token ← peek
  let arg ← if (← takeIf "&") || (← takeIf "move") then Term.borrow token <$> expr else expr
  return (label.map (Term.labelled · arg)).getD arg

structure ArgumentSlots where
  supplied : List (Term × Param)
  defaults : List Nat

def argumentSlots (atCall : Pos) (params : List Param) (args : List Term) : Except Issue ArgumentSlots := do
  let mut positional := 0
  let mut supplied := #[]
  let mut used := []
  for arg in args do
    let (index,value) ← match arg with
      | .labelled label inner => do
        let some index := params.findIdx? (·.name.text == label.text) | throw ⟨label.pos,"arity","没有同名参数"⟩
        pure (index,inner)
      | _ => pure (positional,arg)
    unless arg matches .labelled .. do positional := positional + 1
    let some param := params[index]? | throw ⟨value.atPos,"arity","实参数量过多"⟩
    if used.contains index then throw ⟨value.atPos,"arity","参数重复给出"⟩
    used := index :: used
    supplied := supplied.push (value,param)
  let missing := params.zipIdx.filter (fun (_,index) => !used.contains index)
  if missing.any (fun (param,_) => param.initial.isNone) then throw ⟨atCall,"arity","缺少必填参数"⟩
  return ⟨supplied.toList,missing.map Prod.snd⟩

private def exprP : Nat → Nat → Bool → Parser Term
  | 0, _, _ => failAt "syntax" "缺少表达式"
  | fuel+1, priority, beforeBlock => do
    let child := fun prio => exprP fuel prio false
    let first ← peek
    let mut value ← if ← has "#" then do
        discard pop
        let label ← ident
        if ← has ":" then gap "尚未检查语句标记"
        pure (.marked label (← child 10))
      else if (← has "-") || (← has "not") then do discard pop; Term.negative first <$> child 10
      else if ← has "(" then do
        discard pop
        let elements ← items ")" (child 0)
        if let [single] := elements then pure single else pure (.aggregate first true elements)
      else if ← takeIf "{" then do
        lines
        let op ← peek
        if ← takeIf "}" then pure (.valueBlock first none)
        else if (← takeIf "return") || (← takeIf "break") || (← takeIf "continue") then do
          let next ← peek
          let value ← if op.text == "return" && next.tag != .newline && !(← has ";") && !(← has "}") then some <$> child 0 else pure none
          lines
          unless ← takeIf "}" do gap "尚未检查出口后的多语句值块"
          pure (.escapeBlock op value)
        else
          if ["let","var","alias"].contains (← peek).text then gap "尚未检查带语句的块表达式"
          let value ← child 0
          let op ← peek
          if op.tag == .sym && ["=","+=","-=","*=","/=","%="].contains op.text then
            discard pop
            lines
            let rhs ← child 0
            lines
            unless ← takeIf "}" do gap "尚未检查多语句块表达式"
            pure (.assignmentBlock op value rhs)
          else
            unless (← peek).tag == .newline || (← has ";") || (← has "}") do
              failAt "syntax" "两个语句之间需要换行或分号"
            lines
            unless ← takeIf "}" do gap "尚未检查带语句的块表达式"
            pure (.valueBlock first (some value))
      else if ← takeIf "define" then do
        let registry ← ident
        let key ← if ← takeIf "." then do
            let key ← ident
            pure (.atom {key with tag := .str})
          else do
            need "["
            let key ← child 0
            need "]"
            pure key
        need "="
        lines
        pure (.registration registry key (← child 0))
      else if ← has "[" then do
        discard pop
        pure (.aggregate first false (← items "]" (child 0)))
      else if ← takeIf "move" then Term.borrow first <$> child 10
      else if ← has "&" then failAt "argument-only" "只允许在实参前传位置"
      else if ← has "match" then do
        discard pop
        let subject ← exprP fuel 0 true
        need "{"
        let arms ← items "}" do
          let pattern ← patternP fuel
          need "=>"
          return (pattern, ← child 0)
        pure (.choose first subject arms)
      else if (← has "if") && (← get).rest[1]?.any (fun token => token.text == "alias" && token.tag == .word) then do
        discard pop
        need "alias"
        let name ← ident
        need "="
        let probe ← exprP fuel 0 true
        unless ← has "{" do failAt "syntax" "条件别名后需要块"
        let yes ← child 0
        let endYes ← get
        lines
        let no ← if ← takeIf "else" then some <$> child 0 else do set endYes; pure none
        pure (.ifAlias name probe yes no)
      else if ← has "if" then do
        discard pop
        let test ← exprP fuel 0 true
        unless ← has "{" do failAt "syntax" "条件后需要块"
        let yes ← child 0
        lines
        need "else"
        lines
        unless (← has "{") || (← has "if") do failAt "syntax" "else 后需要块或条件"
        let no ← child 0
        pure (.choose first test [(.atom {first with text := "true"},yes),(.atom {first with text := "false"},no)])
      else if ["loop","for","with","query","todo"].contains first.text then gap "尚未检查此表达式"
      else if first.tag == .eof || first.tag == .newline ||
          (first.tag == .sym && ([")","]","}",".",",",":",";","->","=>","=","+=","-=","*=","/=","%="].contains first.text || (precedence first.text).isSome)) ||
          (first.tag == .word && ["in","else"].contains first.text) then failAt "syntax" "这里需要表达式"
      else if first.tag == .word || first.tag == .num || first.tag == .str then Term.atom <$> pop
      else gap "尚未检查此表达式起始符"
    for _ in [: (← get).rest.length+1] do
      if (← peek).tag == .newline then
        let next := ((← get).rest.dropWhile (·.tag == .newline)).head?
        if next.any (fun tok => (tok.tag == .sym || tok.tag == .word) &&
            (tok.text == "." || (tok.text != "-" && (precedence tok.text).any (· ≥ priority)))) then lines
      let token ← peek
      if ← takeIf "." then value := .project value (← ident)
      else if ← takeIf "[" then
        let key ← child 0
        need "]"
        value := .index token value key
      else if (← takeIf "?") || (← takeIf "!") then value := .optional token value
      else if ← takeIf "(" then
        let args ← items ")" (callArg (child 0))
        match value with
        | .atom name => value := .call name args
        | .project base member => value := .memberCall base member args
        | _ => throw ⟨token.pos,"syntax","这里需要可调用的名字或方法"⟩
      else if ← has "{" then
        if beforeBlock then break
        let some name := (match value with
          | .atom name => some name
          | .project (.atom owner) field => some {owner with text := owner.text ++ "." ++ field.text}
          | _ => none) | break
        if name.tag != .word then break
        discard pop
        let fields ← items "}" do
          let field ← ident
          need ":"
          return (field, ← child 0)
        value := .record name fields
      else
        let token ← peek
        if token.tag != .word && token.tag != .sym then break
        let some level := precedence token.text | break
        if level < priority then break
        discard pop
        lines
        value := .binary token value (← exprP fuel (level+1) beforeBlock)
    return value

def expression (fuel priority : Nat) := exprP fuel priority false

inductive Condition where
  | test (term : Term)
  | bind (name : Token) (isAlias : Bool) (term : Term)

private def conditions (fuel : Nat) : Parser (List Condition) := do
  let mut clauses := #[]
  for _ in [: (← get).rest.length+1] do
    let bind ← takeIf "let"
    let alias ← if bind then pure false else takeIf "alias"
    if bind || alias then
      unless (← peek).tag == .word do gap "尚未检查条件解构"
      let name ← ident
      need "="
      clauses := clauses.push (.bind name alias (← exprP fuel 0 true))
    else clauses := clauses.push (.test (← exprP fuel 0 true))
    unless ← takeIf "," do return clauses.toList
    lines
  failAt "syntax" "条件列表没有结束"

inductive Command where
  | anchored (label : Token) (command : Command)
  | bind (pattern : MatchPattern) (writable : Bool) (ty : Option Ty) (init : Term)
  | alias (name : Token) (target : Term)
  | assign (place : Term) (op : Token) (value : Term)
  | eval (expr : Term)
  | ret (token : Token) (value : Option Term)
  | suspend (token : Token) (label : Option Token)
  | startTask (token target : Token) (args : List Term)
  | register (token registry : Token) (key value : Term)
  | loopExit (token : Token)
  | inputs (name record : Token) (body : List Command)
  | events (name event : Token) (body : List Command)
  | emit (token : Token) (value : Term)
  | collectionEach (pattern : MatchPattern) (source : Term) (body : List Command)
  | queryEach (token : Token) (pairs : Nat) (pattern : MatchPattern) (terms : List (Token × String)) (body : List Command)
  | range (name : Token) (start stop : Term) (body : List Command)
  | conditional (token : Token) (clauses : List Condition) (yes no : List Command)
  | guardElse (token : Token) (clauses : List Condition) (otherwise : List Command)
  | whileDo (condition : Term) (body : List Command)
  | repeatDo (body : List Command)
  | cleanup (body : List Command)
  | withTicket (name : Token) (issuer : Term) (body : List Command)

def Command.unmarked : Command → Command
  | .anchored _ command => command
  | command => command

private def separator : Parser Bool := do
  return (← peek).tag == .eof || (← peek).tag == .newline || (← has ";") || (← has "}")

private def commandList (pkg : String) (vars : List String) : Nat → Bool → Parser (List Command)
  | 0, _ => failAt "syntax" "块嵌套没有结束"
  | fuel+1, nested => do
    let block := do
      need "{"
      commandList pkg vars fuel true
    lines
    let mut out := #[]
    for _ in [: (← get).rest.length+1] do
      let head ← peek
      if head.tag == .eof then
        if nested || !(← get).rest.isEmpty then failAt "syntax" "块缺少右花括号"
        return out.toList
      if nested && (← takeIf "}") then return out.toList
      let rest := (← get).rest
      let label ← if head.text == "#" && head.tag == .sym && rest[2]?.any (fun tok => tok.tag == .sym && tok.text == ":") then do
          need "#"
          let label ← ident
          need ":"
          lines
          pure (some label)
        else pure none
      let head ← peek
      let exprFuel := (← get).rest.length+1
      let expr := expression exprFuel 0
      let beforeBlock := exprP exprFuel 0 true
      let cmd ← if (← takeIf "let") || (← takeIf "var") then do
        let pattern ← patternP exprFuel
        let ty ← if ← takeIf ":" then some <$> typeExpr pkg vars (← get).rest.length else pure none
        need "="
        pure (.bind pattern (head.text == "var") ty (← expr))
      else if ← takeIf "with" then do
        let name ← ident
        need "="
        let issuer ← beforeBlock
        pure (.withTicket name issuer (← block))
      else if ← takeIf "alias" then do
        let name ← ident
        need "="
        pure (.alias name (← expr))
      else if ← takeIf "return" then do
        pure (.ret head (← if ← separator then pure none else some <$> expr))
      else if ← takeIf "yield" then do
        let label ← if ← takeIf "#" then some <$> ident else pure none
        pure (.suspend head label)
      else if ← takeIf "emit" then pure (.emit head (← expr))
      else if ← takeIf "start" then do
        let name ← peek
        let target := {name with text := ← path}
        need "("
        pure (.startTask head target (← items ")" (callArg expr)))
      else if ← takeIf "define" then do
        let registry ← ident
        let key ← if ← takeIf "." then do
            let key ← ident
            pure (.atom {key with tag := .str})
          else do
            need "["
            let key ← expr
            need "]"
            pure key
        need "="
        lines
        pure (.register head registry key (← expr))
      else if (← takeIf "break") || (← takeIf "continue") then pure (.loopExit head)
      else if ← takeIf "for" then do
        let pattern ← patternP exprFuel
        need "in"
        let sourceToken ← peek
        let mut pairs := 0
        for _ in [: (← get).rest.length] do
          unless ← takeIf "pairs" do break
          need "("
          lines
          pairs := pairs+1
        if ← takeIf "query" then
          need "("
          let terms ← items ")" do
            let excluded ← takeIf "not"
            let writable ← if excluded then pure false else takeIf "&"
            let first ← peek
            let component := {first with text := ← path}
            let optional ← if excluded || writable then pure false else takeIf "?"
            pure (component, if excluded then "exclude" else if writable then "write" else if optional then "optional" else "read")
          for _ in [:pairs] do lines; need ")"
          pure (.queryEach sourceToken pairs pattern terms (← block))
        else
          if pairs != 0 then gap "尚未检查非查询源的配对"
          let .atom name := pattern | do
            let source ← beforeBlock
            pure (.collectionEach pattern source (← block))
          if ← takeIf "inputs" then
            need "("
            lines
            let [.atom record] ← items ")" expr | throw ⟨sourceToken.pos,"input-source","inputs 的迭代需要一个输入类型"⟩
            pure (.inputs name record (← block))
          else if ← takeIf "events" then
            need "("
            let event ← ident
            need ")"
            pure (.events name event (← block))
          else
            let source ← beforeBlock
            let inner ← block
            if let .binary op start stop := source then
              if op.text == ".." then pure (.range name start stop inner)
              else pure (.collectionEach pattern source inner)
            else pure (.collectionEach pattern source inner)
      else if ← takeIf "if" then do
        let mut arms := []
        let mut token := head
        let mut otherwise := []
        for _ in [: (← get).rest.length+1] do
          let clauses ← conditions exprFuel
          arms := (token,clauses,← block) :: arms
          let afterYes ← get
          lines
          unless ← takeIf "else" do set afterYes; break
          lines
          token ← peek
          unless ← takeIf "if" do otherwise ← block; break
        let [chain] := arms.foldl (fun tail (start,tests,body) => [Command.conditional start tests body tail]) otherwise
          | failAt "syntax" "条件语句缺少分支"
        pure chain
      else if ← takeIf "guard" then do
        let clauses ← conditions exprFuel
        lines
        need "else"
        pure (.guardElse head clauses (← block))
      else if ← takeIf "loop" then pure (.repeatDo (← block))
      else if ← takeIf "while" then do
        let condition ← beforeBlock
        pure (.whileDo condition (← block))
      else if ← takeIf "defer" then pure (.cleanup (← block))
      else do
        let left ← expr
        let op ← peek
        if op.tag == .sym && ["=","+=","-=","*=","/=","%="].contains op.text then
          discard pop
          lines
          pure (.assign left op (← expr))
        else pure (.eval left)
      unless ← separator do
        let next ← peek
        if next.tag == .num || next.tag == .str || (next.tag == .word && !["as","is","in","else"].contains next.text) || [")","]",",","{"].contains next.text then
          failAt "syntax" "两个语句之间需要换行或分号"
        if ["fn","task","action","system","phase","stage","struct","component","resource","enum"].contains head.text then
          failAt "syntax" "语句在这里应当结束"
        gap "尚未检查此表达式后缀或语句延续"
      discard (takeIf ";")
      lines
      if let some mark := label then
        unless cmd matches .assign .. | .bind .. | .eval .. | .conditional .. | .range .. | .inputs .. | .events .. | .collectionEach .. | .queryEach .. | .whileDo .. | .repeatDo .. | .ret .. do
          throw ⟨mark.pos,"syntax","此类语句不能加标记"⟩
        out := out.push (.anchored mark cmd)
      else out := out.push cmd
    failAt "syntax" "块没有结束"

def commands (pkg : String) (vars : List String) : Parser (List Command) :=
  do commandList pkg vars ((← get).rest.length+1) true

end Front
