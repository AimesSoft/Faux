import Faux.Core.Artifact

namespace Faux.Core
open Lean

abbrev Check := Except String
def require (ok : Bool) (msg : String) : Check Unit := unless ok do throw msg
def need (x : Option α) (msg : String) : Check α := x.elim (.error msg) .ok
def distinct [BEq α] (xs : List α) := xs.eraseDups.length == xs.length
def Id.label (id : Id) := id.pkg ++ "::" ++ id.name
def lookup (ds : List Decl) (id : Id) := need (ds.find? (·.id == id)) ("unknown declaration " ++ id.label)
def Body.get (b : Body) (key : String) := need (b.nodes.find? (·.key == key)) ("unknown node " ++ key)
def unitTy := Ty.prim "unit"
def intTy := Ty.prim "i32"
def boolTy := Ty.prim "bool"
def arrayTy := Ty.app (.prim "array")
def optionTy := Ty.app (.prim "optional")
def tupleTy (items : List Ty) := items.foldl Ty.app (.prim "tuple")
def specialize (types : List (String × Ty)) : Ty → Ty
  | .var k => (types.lookup k).getD (.var k)
  | .app h t => .app (specialize types h) (specialize types t)
  | t => t
def Decl.instanceFor (d : Decl) (p : Plan) : Decl := Id.run do
  let sub := specialize (d.generics.zip p.types)
  return {d with api := {d.api with result := sub d.api.result, params := d.api.params.map fun s => {s with ty := sub s.ty}}}
def fitsInt (v : Int) := v >= -2147483648 && v <= 2147483647
def literalFits (ty : Ty) (v : Json) : Bool := match ty with
  | .prim "unit" => v == .null
  | .prim "bool" => v.getBool?.isOk
  | .prim "i32" => v.getInt?.toOption.any fitsInt
  | .prim "text" => v.getStr?.isOk
  | _ => false

def expectedTick : Op → Option Tick
  | .apply _ => some .call | .next _ => some .next | .loop => some .back
  | .spawn => some .spawn | .start _ => some .start | _ => none

def coversAll : Pattern → Bool | .any | .bind _ => true | _ => false

def coverage (ds : List Decl) (ty : Ty) (patterns : List Pattern) : Bool :=
  patterns.any coversAll || (match ty with
    | .named id => (lookup ds id).toOption.any fun d => d.kind == .variant && d.members.all (fun m => m.fallback.isSome || patterns.any fun pat =>
        match pat with | .tag k ps => k == m.name && ps.length == (if m.ty == unitTy then 0 else 1) && ps.all coversAll | _ => false)
    | .prim "bool" => patterns.contains (.literal (toJson true)) && patterns.contains (.literal (toJson false))
    | _ => false)

def checkPlan (ds : List Decl) (p : Plan) (args : List Node) : Check Decl := do
  let d ← lookup ds p.target
  require (p.types.length == d.generics.length) "generic arity"
  let d := d.instanceFor p
  require (p.slots.map Prod.fst == d.api.params.map Slot.key) "parameter identities/order"
  let mut used := []
  for (slot, (_, origin)) in d.api.params.zip p.slots do
    let index ← match origin with
    | .defaultValue => require slot.defaultRoot.isSome "missing default"; pure none
    | .receiver => require p.receiver "missing receiver"; pure (some 0)
    | .arg i => pure (some (i + (if p.receiver then 1 else 0)))
    if let some i := index then
      let arg ← need args[i]? "argument index"
      require (arg.ty == slot.ty && (match slot.mode with | .val => arg.access == .value | .ref => arg.access != .value | .inout => arg.access == .write | .own => match arg.op with | .localPos _ => true | _ => false)) "argument type/mode"
      used := i :: used
  require (distinct used && used.length == args.length) "arguments not used exactly once"
  return d

def scopes (api : Interface) (b : Body) : List (String × List Slot) := Id.run do
  let mut ctx := [(b.root,api.params ++ api.captures)]
  let mut earlier := []
  for s in api.params do
    if let some k := s.defaultRoot then ctx := (k,earlier)::ctx
    earlier := s::earlier
  for n in b.nodes.reverse do
    let env := (ctx.lookup n.key).getD []
    for (edge,i) in n.edges.zipIdx do
      let slots := match n.op with
        | .bind s | .alias s => if i == 1 then s :: env else env
        | _ => env
      ctx := (edge.child,slots)::ctx
  return ctx

def checkNode (ds : List Decl) (api : Interface) (scope : List Slot) (patch : Bool) (n : Node) (kids : List Node) : Check Unit := do
  let ts := kids.map Node.ty
  let same := fun (ins : List Ty) (out : Ty) => ts == ins && n.ty == out
  require (n.tick == expectedTick n.op) "fuel annotation"
  require (n.access == (match n.op with
    | .resource _ | .component _ => .write
    | .localPos k => if (scope.find? (·.key == k)).any (·.mode == .inout) then .write else .read
    | .field _ | .index | .inside => (kids.head?.map Node.access).getD .value | _ => .value)) "access"
  for (e,c) in n.edges.zip kids do
    let mode := match n.op with
      | .arguments plan => Id.run do
        let idx := n.edges.idxOf e
        let origin := if plan.receiver && idx == 0 then Origin.receiver else .arg (idx - (if plan.receiver then 1 else 0))
        return ((lookup ds plan.target).toOption.bind fun d => ((d.api.params.zip plan.slots).find? (fun x => x.2.2 == origin)).map (fun x => x.1.mode))
      | .next names => (names[n.edges.idxOf e]?.bind fun k => (api.params.find? (·.key == k)).map Slot.mode)
      | _ => none
    require (e.use == (if mode == some .own then .consume else if c.access == .value then .read else if n.op == .load && n.ty == optionTy c.ty then .probe else .forward)) "operand use"
  let ok ← match n.op with
  | .lit v => pure (kids.isEmpty && literalFits n.ty v)
  | .local k | .localPos k => pure (kids.isEmpty && (scope.find? (·.key == k)).any (·.ty == n.ty))
  | .bind slot | .alias slot => pure (same [slot.ty,n.ty] n.ty && kids[1]?.any (·.access == .value) &&
      kids.head?.any (fun k => if n.op == .bind slot then k.access == .value else k.access != .value && (slot.mode != .inout || k.access == .write)))
  | .resource id => do let d ← lookup ds id; pure (d.kind == .resource && same [] d.api.result)
  | .field name => do
    let some (.named id) := ts.head? | throw "not a record position"
    let d ← lookup ds id
    pure (kids.length == 1 && n.access != .value && d.members.any fun m => m.name == name && m.ty == n.ty)
  | .index => pure (n.access != .value && same [arrayTy n.ty,intTy] n.ty)
  | .inside => pure (n.access != .value && same [optionTy n.ty] n.ty)
  | .spawn => pure (same [] (.prim "entity"))
  | .query required => do
    for id in required do require ((← lookup ds id).kind == .component) "query requires component"
    pure (distinct required && same [] (.prim "cursor"))
  | .advance => pure (same [.prim "cursor"] (optionTy (.prim "entity")))
  | .convert => pure ((ts == [intTy] && n.ty == boolTy) || (ts == [boolTy] && n.ty == intTy) || ts == [n.ty])
  | .insert => pure (match kids with
    | [table,key,v] => table.ty == .app (.app (.prim "map") key.ty) v.ty && table.access == .write && key.access == .value && v.access == .value && n.ty == unitTy | _ => false)
  | .destroy => pure (same [.prim "entity"] unitTy)
  | .component id | .install id | .remove id => do
    let d ← lookup ds id
    pure (d.kind == .component && (match n.op with
      | .install _ => same [.prim "entity",.named id] unitTy
      | .remove _ => same [.prim "entity"] unitTy | _ => same [.prim "entity"] (.named id)))
  | .load => pure (kids.length == 1 && kids.head?.any (fun c => c.access != .value && (c.ty == n.ty || optionTy c.ty == n.ty)))
  | .store => pure (ts.length == 2 && ts[0]? == ts[1]? && n.ty == unitTy && kids.head?.any (·.access == .write))
  | .binary op => pure (["add","sub","mul","div","eq","lt"].contains op && same [intTy,intTy] (if ["eq","lt"].contains op then boolTy else intTy))
  | .branch => pure (same [boolTy,n.ty,n.ty] n.ty)
  | .block => pure (n.ty == (ts.getLast?.getD unitTy))
  | .mark label => pure (same [n.ty] n.ty && n.key == label)
  | .next names => pure (patch && distinct names && names.length == kids.length && n.ty == api.result &&
      (names.zip kids).all fun (k,arg) => api.params.any fun s => s.key == k && s.ty == arg.ty &&
        (match s.mode with | .val => arg.access == .value | .ref => arg.access != .value | .inout => arg.access == .write | .own => match arg.op with | .localPos _ => true | _ => false))
  | .ret => pure (same [api.result] api.result)
  | .yield => pure (same [] unitTy)
  | .loop => pure (same [unitTy] unitTy)
  | .brk _ | .cont _ => pure (same [] unitTy)
  | .emit => pure (kids.length == 1 && n.ty == unitTy && (ts.head?.any fun t => match t with | .named _ => true | _ => false))
  | .events id => do let _ ← lookup ds id; pure (same [] (arrayTy (.named id)))
  | .inputs => pure (same [] (arrayTy (.prim "input")))
  | .constant id => do let d ← lookup ds id; pure (d.kind == .constant && same [] d.api.result)
  | .registryGet id => do let d ← lookup ds id; pure (d.kind == .registry && same [.prim "text"] d.api.result)
  | .construct "record" names => do
    let .named id := n.ty | throw "record type"
    let d ← lookup ds id
    pure ([Kind.record,.resource,.component].contains d.kind && distinct names && names.length == ts.length &&
      (names.zip ts).all (fun (k,t) => d.members.any (fun m => m.name == k && m.ty == t)) &&
      d.members.all (fun m => names.contains m.name || m.initial.isSome))
  | .construct "tuple" [] => pure (n.ty == tupleTy ts)
  | .construct "array" [] => pure (match n.ty with | .app (.prim "array") t => ts.all (· == t) | _ => false)
  | .construct "none" [] => pure (match n.ty with | .app (.prim "optional") _ => ts.isEmpty | _ => false)
  | .lift => pure (ts.length == 1 && ts.head?.any (fun t => n.ty == optionTy t))
  | .arguments plan => do let _ ← checkPlan ds plan kids; pure (n.ty == .prim "args")
  | .apply plan | .start plan | .schedule plan => do
    let d := (← lookup ds plan.target).instanceFor plan
    let kindOk := match n.op with | .start _ => d.kind == .task | .schedule _ => d.kind == .action | _ => d.kind == .function
    let arg := kids.getLast?
    pure (kindOk && arg.any (·.op == .arguments plan) && (match n.op with
      | .apply _ => same [.prim "args"] d.api.result | .start _ => same [.prim "args"] unitTy
      | _ => same [intTy,.prim "args"] unitTy))
  | .construct "variant" [tag] => do
    let .named id := n.ty | throw "variant type"
    let d ← lookup ds id
    pure (d.kind == .variant && d.members.any fun m => m.name == tag && ts == (if m.ty == unitTy then [] else [m.ty]))
  | .matchOn ps => pure (kids.length == ps.length+2 && kids.tail.all (·.ty == n.ty) && kids.getLast?.any (·.op == .miss) &&
      ts.head?.any (fun t => coverage ds t ps) && distinct ps && !ps.dropLast.any coversAll)
  | .miss => pure kids.isEmpty
  | .register id _ => do let d ← lookup ds id; pure (d.kind == .registry && same [d.api.result] unitTy)
  | .withScope _ | .deferScope _ => pure (same [n.ty,unitTy] n.ty)
  | _ => throw ("unsupported instruction " ++ (toJson n.op).compress)
  unless (match n.op with | .load | .store | .insert | .field _ | .index | .inside | .alias _ | .arguments _ | .next _ => true | _ => false) do
    require (kids.all (·.access == .value)) "position used as value"
  if n.op == .store then require (kids[1]?.any (·.access == .value)) "storing position"
  require ok "operand/result mismatch"

def checkBody (ds : List Decl) (id : Id) (api : Interface) (patch : Bool) (b : Body) : Check Unit := do
  let mut seen : List Node := []
  let mut used : List String := []
  let contexts := scopes api b
  for n in b.nodes do
    let atNode := id.label ++ "/" ++ n.key ++ ": "
    require (!n.key.isEmpty && n.key != "$entry" && !seen.any (·.key == n.key) && n.site.pkg == id.pkg) (atNode ++ "identity/source")
    let kids ← n.edges.mapM fun e => need (seen.find? (·.key == e.child)) (atNode ++ "missing earlier child " ++ e.child)
    (checkNode ds api ((contexts.lookup n.key).getD []) patch n kids).mapError (atNode ++ ·)
    seen := n :: seen
    used := n.edges.map Edge.child ++ used
  let root ← b.get b.root
  require (root.ty == api.result && root.access == .value) (id.label ++ ": root result")
  let roots := b.root :: (api.params.filterMap Slot.defaultRoot)
  require (distinct (roots ++ used) && roots.length + used.length == seen.length && roots.all (fun k => seen.any (·.key == k))) "not a tree/default forest"
  for s in api.params do
    if let some k := s.defaultRoot then require ((← b.get k).ty == s.ty) "default type"
  let mut depths : List (String × Nat) := []
  let mut moved : List String := []
  for n in b.nodes do
    match n.op with
    | .local k | .localPos k => require (!moved.contains k) (id.label ++ "/" ++ n.key ++ ": use after move")
    | _ => pure ()
    for edge in n.edges do
      if edge.use == .consume then
        let source ← b.get edge.child
        let .localPos k := source.op | throw "move requires slot"
        let slot ← need (((contexts.lookup n.key).getD []).find? (·.key == k)) "move out of scope"
        require (slot.mode == .own && !k.startsWith "host." && !moved.contains k) "not owned or already moved"
        moved := k::moved
  for n in b.nodes.reverse do
    let enclosing := (depths.lookup n.key).getD 0
    match n.op with
    | .brk k | .cont k => require (k < enclosing) (id.label ++ "/" ++ n.key ++ ": not in loop")
    | _ => pure ()
    if enclosing != 0 then require (!n.edges.any (·.use == .consume)) "move inside loop"
    for e in n.edges do depths := (e.child,enclosing + (if n.op == .loop then 1 else 0))::depths
    if n.op == .miss then require (b.nodes.any fun parent => match parent.op with
      | .matchOn _ => parent.edges.getLast?.any (·.child == n.key) | _ => false) "orphan match miss"

structure Saved where
  point : Anchor
  slots : List Slot
  parents : List (String × List Edge)
  places : List String
  cursors : List String
  owned : List String
  layerStack : Bool
  meteringOwner : Bool := true
  deriving ToJson

def saves (id : Id) (api : Interface) (b : Body) : List Saved := Id.run do
  let mut paths : List (String × List (String × List Edge)) := []
  let scopeTable := scopes api b
  let mut out := []
  for n in b.nodes.reverse do
    let path := (paths.lookup n.key).getD []
    if n.op == .yield || n.tick == some .call || n.tick == some .next then
      let slots := (scopeTable.lookup n.key).getD []
      let operands := path.flatMap (fun entry => entry.2.filterMap (fun e => (b.get e.child).toOption))
      let places := (slots.filter (fun s => [.ref,.inout].contains s.mode)).map Slot.key ++ (operands.filter (·.access != .value)).map Node.key
      let cursors := (slots.filter (·.ty == .prim "cursor")).map Slot.key ++ (operands.filter (·.ty == .prim "cursor")).map Node.key
      out := ⟨⟨id,n.key⟩,slots,path,places,cursors,(slots.filter (·.mode == .own)).map Slot.key,true,true⟩ :: out
    let mut prev := []
    for (edge,i) in n.edges.zipIdx do
      let live := match n.op with
        | .branch | .block => []
        | .matchOn _ => if i == 0 then [] else n.edges.take 1
        | _ => prev.reverse
      paths := (edge.child,(n.key,live)::path) :: paths
      prev := edge :: prev
  return out

structure Program where
  host : String
  mods : List String
  ds : List Decl
  regions : List (Anchor × Woven)

def topo [BEq κ] (key : α → κ) (after : α → List κ) (xs : List α) : Check (List α) := do
  let mut left := xs
  let mut done_ := []
  for _ in xs do
    let x ← need (left.find? fun item => (after item).all fun k => done_.any (fun y => key y == k)) "order cycle or missing predecessor"
    left := left.filter (fun y => key x != key y)
    done_ := done_ ++ [x]
  return done_

def anchorApi (ds : List Decl) (a : Anchor) : Check Interface := do
  let d ← lookup ds a.decl
  let b ← need d.body "target has no body"
  if a.key == "$entry" then return {d.api with captures := d.api.params}
  let n ← b.get a.key
  require (n.access == .value) "cannot patch a position"
  let captures := ((scopes d.api b).lookup a.key).getD []
  if let .apply plan := n.op then return {((← lookup ds plan.target).instanceFor plan).api with captures}
  return {result := n.ty,captures}

def Patch.bodyApi (p : Patch) : Interface :=
  let params := p.api.params.map fun s => {s with defaultRoot := none}
  let captures := p.api.captures.map fun s => {s with key := "host." ++ s.key, defaultRoot := none}
  match p.advice with
  | .before | .after => ⟨params,unitTy,captures⟩
  | .map => ⟨params,p.api.result,⟨"$result",p.api.result,.val,none⟩ :: captures⟩
  | _ => ⟨params,p.api.result,captures⟩

def captureFits (visible used : Slot) := visible.key == used.key && visible.ty == used.ty && used.mode != .own &&
  (used.mode != .inout || visible.mode == .inout)

def linkShapes (as : List Artifact) : Check Program := do
  let host ← need as.head? "missing base artifact"
  let mut ds := as.flatMap Artifact.decls
  let ps := as.flatMap Artifact.patches
  require (distinct (as.map Artifact.pkg) && distinct (ds.map Decl.id ++ ps.map Patch.id)) "duplicate package/declaration"
  for a in as do
    require (a.format == 1 && a.base == host.base) "format/base version mismatch"
    require (a.decls.all (·.id.pkg == a.pkg) && a.patches.all (·.id.pkg == a.pkg)) "foreign declaration owner"
    for ext in a.extensions do
      let d ← lookup ds ext.target
      require ([Kind.variant,.record,.uniqueRecord,.component,.resource].contains d.kind) "not extensible"
      require (distinct ((d.members ++ ext.members).map Member.name)) "duplicate member"
      for m in ext.members do
        if d.kind == .variant then require (m.fallback.any fun k => d.members.any (fun old => old.name == k && old.ty == m.ty)) "missing/incompatible fallback"
        else require m.initial.isSome "extension requires default"
      ds := ds.map fun item => if item.id == d.id then {item with members := item.members ++ ext.members} else item
  for a in as do
    for i in a.imports do
      let d ← lookup ds i.target
      let api ← i.anchor.elim (pure d.api) (fun k => anchorApi ds ⟨i.target,k⟩)
      require (d.kind == i.kind && api.result == i.api.result && i.api.params.all (fun s => api.params.contains s) &&
        i.members.all (fun m => d.members.any fun h => h.name == m.name && h.ty == m.ty) &&
        i.api.captures.all (fun used => api.captures.any (captureFits · used))) ("import shape " ++ i.target.label)
      require ((!d.effects.read || i.allowed.read) && (!d.effects.write || i.allowed.write) && (!d.effects.suspend || i.allowed.suspend)) "import effect"
  return ⟨host.pkg,as.tail.map Artifact.pkg,ds,[]⟩

def weaveCode (shapes : Program) (ps : List Patch) (active : Id → Bool) : Check Program := do
  let ds := shapes.ds
  for d in ds.filter (fun d => active d.id) do
    if let some b := d.body then checkBody ds d.id d.api false b
  let sorted ← topo Patch.id Patch.after ps
  for p in sorted do
    let target ← anchorApi ds p.target
    require (target.params == p.api.params && target.result == p.api.result &&
      p.api.captures.all (fun used => target.captures.any (captureFits · used))) ("patch interface " ++ p.id.label)
    if let some b := p.body then checkBody ds p.id p.bodyApi true b
    else require (match p.advice with | .add _ | .scale _ | .atLeast _ | .atMost _ => p.api.result == intTy | _ => false) "missing patch body"
  let mut regions := []
  for d in ds.filter (fun d => active d.id) do
    if let some b := d.body then
      let root ← b.get b.root
      for n in ({root with key := "$entry"} :: b.nodes) do
        let a := Anchor.mk d.id n.key
        regions := (a,⟨n,sorted.filter (·.target == a)⟩) :: regions
  return {shapes with regions}

def link (as : List Artifact) : Check Program := do
  weaveCode (← linkShapes as) (as.flatMap Artifact.patches) (fun _ => true)

end Faux.Core
