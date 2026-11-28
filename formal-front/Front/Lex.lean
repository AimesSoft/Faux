import Front.Alphabet

namespace Front

structure Pos where
  line : Nat
  col : Nat
  deriving BEq, Repr, Inhabited

structure Issue where
  pos : Pos
  rule : String
  msg : String
  deriving Repr

inductive Tag where
  | word | num | str | sym | newline | eof
  deriving BEq, Repr, Inhabited

structure Token where
  tag : Tag
  text : String
  pos : Pos
  deriving Repr, Inhabited

private def wordAlias : String → String
  | "faux" => "false" | "vrai" => "true" | "zzz" => "yield" | s => s

private def punct := ["???", "??", "..", "->", "=>", "==", "!=", "<=", ">=", "<<", ">>",
  "+=", "-=", "*=", "/=", "%=", "→", "⇒", "≠", "≤", "≥", "∅", "🩹", "…"]

private def symbol : String → Tag × String
  | "→" => (.sym, "->") | "⇒" => (.sym, "=>") | "≠" => (.sym, "!=")
  | "≤" => (.sym, "<=") | "≥" => (.sym, ">=") | "∅" => (.word, "none")
  | "🩹" => (.word, "patch") | "…" | "???" => (.word, "todo") | s => (.sym, s)

private def quoted (start : Pos) (col : Nat) (out : List Char) : List Char → Except Issue (String × Nat × List Char)
  | [] => throw ⟨start, "string", "字符串没有结束"⟩
  | '"' :: tail => return (String.ofList out.reverse, col+1, tail)
  | '\\' :: esc :: tail => do
    let some c := ([('n','\n'), ('t','\t'), ('"','"'), ('\\','\\')].lookup esc)
      | throw ⟨⟨start.line,col+1⟩, "escape", "不认识的转义"⟩
    quoted start (col+2) (c::out) tail
  | c :: tail => quoted start (col+1) (c::out) tail

private def lineTokens (line : Nat) : Nat → Nat → List Char → Array Token → Except Issue (Array Token)
  | _, _, [], out | _, _, '/' :: '/' :: _, out => return out
  | 0, col, _ :: _, _ => throw ⟨⟨line,col⟩, "internal", "扫描没有前进"⟩
  | fuel+1, col, c::cs, out => do
    let pos := ⟨line,col⟩
    let push := fun tag text => out.push ⟨tag,text,pos⟩
    if c.isWhitespace then return ← lineTokens line fuel (col+1) cs out
    if c == '"' then
      let (s, next, tail) ← quoted pos (col+1) [] cs
      return ← lineTokens line fuel next tail (push .str s)
    if nameStart c then
      let (suffix,tail) := cs.span nameRest
      return ← lineTokens line fuel (col+1+suffix.length) tail (push .word (wordAlias (String.ofList (c::suffix))))
    if c.isDigit then
      let (digits,rest) := cs.span fun x => x.isDigit || x == '_'
      let (frac,rest) := match rest with
        | '.' :: d :: ds => if d.isDigit then
            let (more,tail) := ds.span fun (x : Char) => x.isDigit || x == '_'
            ('.'::d::more,tail) else ([], rest)
        | _ => ([],rest)
      let (suffix,tail) := rest.span nameRest
      let text := String.ofList ((c::digits) ++ frac ++ suffix)
      return ← lineTokens line fuel (col+text.length) tail (push .num text)
    let head := c::cs
    let some raw := punct.find? (fun s => s.toList.isPrefixOf head) <|>
        (if "()[]{},:;.=<>+-*/%&?!#".toList.contains c then some (String.singleton c) else none)
      | throw ⟨pos,"character",s!"不认识的字符 `{c}`"⟩
    let (tag,text) := symbol raw
    lineTokens line fuel (col+raw.length) (head.drop raw.length) (push tag text)

def lex (source : String) : Except Issue (Array Token) := do
  let mut out := #[]
  let mut endPos := ⟨1,1⟩
  for (text, index) in (source.splitOn "\n").zipIdx do
    if index > 0 then out := out.push ⟨.newline,"\n",endPos⟩
    let chars := text.toList
    out ← lineTokens (index+1) chars.length 1 chars out
    endPos := ⟨index+1,chars.length+1⟩
  return out.push ⟨.eof,"",endPos⟩

end Front
