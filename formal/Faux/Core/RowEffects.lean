import Faux.Core.Eval

namespace Faux.Core.RowEffects

/- 对实际 Eval 计算的效果推导。没有读任意 Work、结构编辑或挂起规则。 -/
inductive Confined (readable writable : Nat → Prop) : {α : Type} → Eval α → (α → Prop) → Prop where
  | ret (ok : post value) : Confined readable writable (pure value) post
  | fail (signal : Signal) : Confined readable writable (throw signal) post
  | seq (first : Confined readable writable computation intermediate)
      (rest : ∀ value, intermediate value → Confined readable writable (later value) post) :
      Confined readable writable (computation >>= later) post
  | read (cap : readable loc.root) : Confined readable writable (positionAt owner node (.read loc) msg) (fun _ => True)
  | project (cap : readable loc.root) : Confined readable writable (positionAt owner node (.project loc step) msg) (fun next => next.root = loc.root)
  | assign (cap : writable loc.root) : Confined readable writable (positionAt owner node (.edit loc (.assign value)) msg) (fun _ => True)

structure Preserved (wr : Nat → Prop) (before after : Work) : Prop where
  other : ∀ root, ¬ wr root → after.machines root = before.machines root
  shape : (after.entities,after.components,after.resources,after.cells,after.serial,after.nextEntity) =
    (before.entities,before.components,before.resources,before.cells,before.serial,before.nextEntity)

private theorem identical (wr : Nat → Prop) (state : Work) : Preserved wr state state := ⟨by simp,rfl⟩

private theorem assigned {before : Work} (change : before.edit loc (.assign value) = some heap) (cap : wr loc.root) :
    Preserved wr before {before with toHeap := heap} := by
  constructor
  · have eqn := congrArg (Option.map Heap.machines) change
    rw [heap_edit_eq] at eqn
    unfold Machines.edit at eqn
    intro root outside
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.map_some] at eqn
    obtain ⟨_,_,_,_,updated⟩ := eqn
    change heap.machines root = _
    rw [← Option.some.inj updated]; simp [Machines.set, show root ≠ loc.root by intro eqn; exact outside (eqn ▸ cap)]
  · unfold Heap.edit at change; split at change <;> try contradiction
    split at change <;> cases change; rfl

def Finished (wr : Nat → Prop) (post : α → Prop) (before : Work) : Segment (Except Signal α) → Prop
  | .sleep .. => False
  | .done result after => Preserved wr before after ∧ ∀ v, result = .ok v → post v

theorem confined_frame {run : Eval α} (cert : Confined rd wr run post) (before : Work) : Finished wr post before (run before) := by
  induction cert generalizing before with
  | ret ok => exact ⟨identical _ _,fun _ eqn => Except.ok.inj eqn ▸ ok⟩
  | fail => exact ⟨identical _ _,by simp⟩
  | read cap =>
    simp only [positionAt,Heap.perform]; cases before.machines.read _ <;> exact ⟨identical _ _, by simp⟩
  | project cap =>
    simp only [positionAt,Heap.perform]; cases hit : before.machines.extend _ _ with
    | none => exact ⟨identical _ _,by simp⟩
    | some loc =>
      refine ⟨identical _ _,?_⟩
      simp only [Except.ok.injEq,forall_eq']
      unfold Machines.extend projectAt at hit
      simp only [Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,Option.some.injEq] at hit
      obtain ⟨_,_,_,_,_,_,rfl⟩ := hit; rfl
  | assign cap =>
    simp only [positionAt,Heap.perform]; cases hit : before.edit _ _ with
    | none => exact ⟨identical _ _,by simp⟩
    | some heap => exact ⟨assigned hit cap,by simp⟩
  | @seq _ first _ _ later _ _ _ ih next =>
    specialize ih before
    change Finished _ _ _ ((first before).bind _)
    cases hit : first before with
    | sleep => rw [hit] at ih; contradiction
    | done result state =>
      rw [hit] at ih; obtain ⟨firstFrame,firstValue⟩ := ih
      cases result with
      | error signal => exact ⟨firstFrame,by simp⟩
      | ok value =>
        have tail := next value (firstValue _ rfl) state
        change Finished _ _ _ (later value state)
        cases outcome : later value state <;> rw [outcome] at tail
        · exact ⟨⟨fun root out => (tail.1.other root out).trans (firstFrame.other root out),tail.1.shape.trans firstFrame.shape⟩,tail.2⟩
        · contradiction

def Agree (rd wr : Nat → Prop) (left right : Work) : Prop :=
  ∀ root, rd root ∨ wr root → left.machines root = right.machines root

def SameOutcome (rd wr : Nat → Prop) : Segment (Except Signal α) → Segment (Except Signal α) → Prop
  | .done leftResult left, .done rightResult right => leftResult = rightResult ∧ Agree rd wr left right
  | _, _ => False

private theorem edit_agree (agree : Agree rd wr left right) (cap : wr loc.root) :
    SameOutcome rd wr (positionAt owner node (.edit loc (.assign value)) msg left)
      (positionAt owner node (.edit loc (.assign value)) msg right) := by
  have root := agree loc.root (.inr cap)
  simp only [positionAt, Heap.perform]
  cases leftHit : left.edit loc (.assign value) <;> cases rightHit : right.edit loc (.assign value)
  · exact ⟨rfl,agree⟩
  all_goals
    have leftModel := congrArg (Option.map Heap.machines) leftHit
    have rightModel := congrArg (Option.map Heap.machines) rightHit
    rw [heap_edit_eq] at leftModel rightModel
    unfold Machines.edit at leftModel rightModel
    rw [← root] at rightModel
    cases machine : left.machines loc.root with
    | none => simp [machine] at leftModel rightModel
    | some state =>
      cases applied : state.checkedApply loc.root loc (.assign value) with
      | none => simp [machine, applied] at leftModel rightModel
      | some next =>
        simp [machine, applied] at leftModel rightModel <;>
          (refine ⟨rfl, ?_⟩
           intro index allowed
           change _ = _
           rw [← leftModel, ← rightModel]
           simp [Machines.set, agree index allowed])

theorem confined_agree {run : Eval α} (cert : Confined rd wr run post) (agree : Agree rd wr left right) :
    SameOutcome rd wr (run left) (run right) := by
  induction cert generalizing left right with
  | ret => exact ⟨rfl,agree⟩
  | fail => exact ⟨rfl,agree⟩
  | read cap =>
    rename_i loc _
    have same : left.machines.read loc = right.machines.read loc := by
      unfold Machines.read; rw [agree _ (.inl cap)]
    simp only [positionAt, Heap.perform, ← same]
    cases left.machines.read loc <;> exact ⟨rfl,agree⟩
  | project cap =>
    rename_i loc step _
    have same : left.machines.extend loc step = right.machines.extend loc step := by
      unfold Machines.extend; rw [agree _ (.inl cap)]
    simp only [positionAt, Heap.perform, ← same]
    cases left.machines.extend loc step <;> exact ⟨rfl,agree⟩
  | assign cap => exact edit_agree agree cap
  | @seq _ first _ _ later _ cert _ ih next =>
    have head := ih agree
    have finished := confined_frame cert left
    change SameOutcome _ _ ((first left).bind _) ((first right).bind _)
    cases leftHit : first left with
    | sleep => rw [leftHit] at finished; contradiction
    | done result leftAfter =>
      rw [leftHit] at finished head
      cases rightHit : first right with
      | sleep => rw [rightHit] at head; contradiction
      | done rightResult rightAfter =>
        rw [rightHit] at head
        change result = rightResult ∧ Agree rd wr leftAfter rightAfter at head
        obtain ⟨rfl,equal⟩ := head
        cases result with
        | error => exact ⟨rfl,equal⟩
        | ok value => exact next value (finished.2 _ rfl) equal

private theorem check (result : Check α) (ok : ∀ v, result = .ok v → post v) :
    Confined rd wr (checkedAt owner node result) post := by
  cases result with
  | ok value => exact .ret (ok _ rfl)
  | error msg => exact .fail _

local instance : DecidableEq Use := by intro left right; cases left <;> cases right <;> first | exact isTrue rfl | exact isFalse (by intro h; cases h)

inductive RowSort where | value | position (write : Bool)
  deriving BEq, DecidableEq

def Holds (rd wr : Nat → Prop) : RowSort → Datum → Prop
  | .value, .val _ => True
  | .position mutable, .loc loc => rd loc.root ∧ (mutable = true → wr loc.root)
  | _, _ => False

abbrev Scope := List (String × Bool)

def Scoped (rd wr : Nat → Prop) (scope : Scope) (c : Cursor) :=
  ∀ key flag loc, scope.lookup key = some flag → c.addresses.lookup key = some loc →
    Holds rd wr (.position flag) (.loc loc)

def bare (prog : Loaded) (owner : Id) (node : Node) :=
  ((prog.regions.lookup ⟨owner,node.key⟩).map Woven.layers).getD []

structure Judgment (scope : Scope) (owner : Id) (body : Body) (key : String) where
  sort : RowSort
  effects : Effects
  anchors : List String
  sound : ∀ prog depth c rd wr, c.owner = owner → c.body = body → Scoped rd wr scope c →
    (∀ n ∈ body.nodes, n.key ∈ anchors → bare prog owner n = []) →
    Confined rd wr (eval prog depth c key) (Holds rd wr sort)

private theorem wrap {node : Node} (found : c.body.get key = .ok node)
    (plain : bare prog c.owner node = []) (ordinary : ∀ plan, node.op ≠ .apply plan)
    (inside : Confined rd wr (evalNode prog (eval prog depth) c node) post) :
    Confined rd wr (eval prog (depth+1) c key) post := by
  simp only [eval, found, checkedAt]
  apply Confined.seq (.ret (post := fun n => n = node) rfl)
  rintro _ rfl
  split
  · rename_i plan eqn; exact (ordinary plan eqn).elim
  · unfold enter; unfold bare at plain; rw [plain]; simp only [layers]
    exact .seq inside (fun _ ok => .ret ok)

private theorem node_mem {body : Body} (found : body.get key = .ok node) : node ∈ body.nodes := by
  unfold Body.get need at found
  cases hit : body.nodes.find? (·.key == key) with
  | none => simp [hit] at found
  | some n => simp [hit] at found; subst node; exact List.mem_of_find?_eq_some hit

private def finish {scope : Scope} {owner : Id} {body : Body} {key : String} {node : Node}
    (found : body.get key = .ok node) (sort : RowSort) (effects : Effects) (children : List String)
    (ordinary : ∀ plan, node.op ≠ .apply plan)
    (inside : ∀ prog depth c rd wr, c.owner = owner → c.body = body → Scoped rd wr scope c →
      (∀ n ∈ body.nodes, n.key ∈ children → bare prog owner n = []) →
      Confined rd wr (evalNode prog (eval prog depth) c node) (Holds rd wr sort)) :
    Judgment scope owner body key where
  sort := sort
  effects := unionEffect (directEffect node.op) effects
  anchors := node.key :: children
  sound prog depth c rd wr own same bindings plain := by
    cases depth with
    | zero => exact .fail _
    | succ depth =>
      apply wrap (same ▸ found) (own ▸ plain node (node_mem found) (by simp)) ordinary
      exact inside prog depth c rd wr own same bindings (fun n mem child => plain n mem (by simp [child]))

def infer (scope : Scope) (owner : Id) (body : Body) : (fuel : Nat) → (key : String) →
    Check (Judgment scope owner body key)
  | 0, _ => throw "行体含环"
  | fuel+1, key => do
    match found : body.get key with
    | .error msg => throw msg
    | .ok node =>
      match op : node.op with
      | .lit _ => return finish found .value {} [] (by simp [op]) (by
          intros; simp only [evalNode,op]; exact .seq (check _ (post := fun _ => True) (by simp)) (fun _ _ => .ret trivial))
      | .constant _ => return finish found .value {} [] (by simp [op]) (by
          intros; simp only [evalNode,op]; exact .seq (check _ (post := fun _ => True) (by simp)) (fun _ _ => .ret trivial))
      | .block =>
        match edges : node.edges with
        | [] => return finish found .value {} [] (by simp [op]) (by
            intros; simp only [evalNode,op,edges]; exact .ret trivial)
        | [edge] =>
          if use : edge.use = .consume then throw "行体不得消耗位置"
          else
            let sub ← infer scope owner body fuel edge.child
            return finish found sub.sort sub.effects sub.anchors (by simp [op]) (by
              intros prog depth c rd wr own same bindings plain
              have cert := sub.sound prog depth c rd wr own same bindings plain
              have noMove : (edge.use == .consume) = false := by cases h : edge.use <;> simp_all <;> rfl
              simp only [evalNode,op,edges,List.mapM,List.mapM.loop,noMove,Bool.false_eq_true,ite_false]
              apply Confined.seq (intermediate := fun xs => ∃ v, xs = [v] ∧ Holds rd wr sub.sort v)
              · apply Confined.seq (Confined.seq cert (fun _ ok => .ret ok)); intro value ok
                exact .ret ⟨value,rfl,ok⟩
              · rintro _ ⟨v,rfl,ok⟩; exact .ret ok)
        | _ => throw "未推导多语句块的行效果"
      | .localPos slot =>
        match hitFlag : scope.lookup slot with
        | none => throw ("位置不是本行绑定：" ++ slot)
        | some flag => return finish found (.position flag) {} [] (by simp [op]) (by
          intros prog depth c rd wr own same bindings plain; simp only [evalNode,op]
          apply Confined.seq (check _ (post := fun loc => Holds rd wr (.position flag) (.loc loc)) ?_)
          · exact fun _ ok => .ret ok
          · intro loc result; apply bindings slot flag loc (by assumption)
            cases hit : c.addresses.lookup slot <;> simp_all [need])
      | .load =>
        match edges : node.edges with
        | [edge] =>
          if use : edge.use = .read then
            let base ← infer scope owner body fuel edge.child
            match tag : base.sort with
            | .position flag => return finish found .value base.effects base.anchors (by simp [op]) (by
                intros prog depth c rd wr own same bindings plain
                have sub := base.sound prog depth c rd wr own same bindings plain
                rw [tag] at sub
                simp only [evalNode,op,edges]; simp [use, show (Use.read == Use.consume) = false from rfl, show (Use.read == Use.probe) = false from rfl]
                apply Confined.seq (intermediate := fun loc => rd loc.root) (Confined.seq sub ?_)
                · intro loc cap; exact .seq (.read cap) (fun _ _ => .ret trivial)
                · intro datum cap; cases datum with
                  | loc loc => exact .ret cap.1
                  | _ => contradiction)
            | _ => throw "读操作数不是行位置"
          else throw "行读不接受消耗或探测"
        | _ => throw "读节点需要一个位置"
      | .store =>
        match edges : node.edges with
        | [address,source] =>
          let base ← infer scope owner body fuel address.child
          let rhs ← infer scope owner body fuel source.child
          let ty := (← body.get address.child).ty
          require (ty == (← body.get source.child).ty && ((intFormat ty).isSome || ty == .prim "fix" || ty == .prim "bool")) "行写只接受等类型的标量替换"
          if tags : base.sort = .position true ∧ rhs.sort = .value then
            return finish found .value (unionEffect base.effects rhs.effects) (base.anchors ++ rhs.anchors) (by simp [op]) (by
              intros prog depth c rd wr own same bindings plain
              have lhs := base.sound prog depth c rd wr own same bindings (fun n mem anchor => plain n mem (by simp [anchor]))
              have val := rhs.sound prog depth c rd wr own same bindings (fun n mem anchor => plain n mem (by simp [anchor]))
              rw [tags.1] at lhs; rw [tags.2] at val
              simp only [evalNode,op,edges]; simp
              apply Confined.seq (intermediate := fun loc => wr loc.root) (Confined.seq lhs ?_)
              · intro loc cap
                apply Confined.seq (intermediate := fun _ => True) (Confined.seq val ?_)
                · intro value _; exact .seq (.assign cap) (fun _ _ => .ret trivial)
                · intro datum ok; cases datum <;> first | contradiction | exact .ret True.intro
              · intro datum ok; cases datum <;> first | contradiction | exact .ret (ok.2 rfl))
          else throw "写目标不是可写的行位置，或源不是值"
        | _ => throw "写节点需要位置和值"
      | .field name =>
        match edges : node.edges with
        | [edge] =>
          let base ← infer scope owner body fuel edge.child
          match tag : base.sort with
          | .value => throw "字段投影需要行位置"
          | .position flag => return finish found (.position flag) base.effects base.anchors (by simp [op]) (by
              intros prog depth c rd wr own same bindings plain
              have sub := base.sound prog depth c rd wr own same bindings plain
              rw [tag] at sub
              simp only [evalNode,op,edges]; simp
              apply Confined.seq (intermediate := fun loc => Holds rd wr (.position flag) (.loc loc)) (Confined.seq sub ?_)
              · intro loc cap; apply Confined.seq (.ret (post := fun path => path = [Step.field name]) rfl)
                rintro _ rfl
                apply Confined.seq (intermediate := fun next => next.root = loc.root)
                · exact .seq (.project cap.1) (fun _ eqn => .ret eqn)
                · intro next eqn; apply Confined.ret; simpa [Holds,eqn] using cap
              · intro datum ok; cases datum <;> first | contradiction | exact .ret ok)
        | _ => throw "字段投影需要一个位置"
      | .mark _ =>
        match edges : node.edges with
        | [edge] =>
          let sub ← infer scope owner body fuel edge.child
          return finish found sub.sort sub.effects sub.anchors (by simp [op]) (by
            intros prog depth c rd wr own same bindings plain
            simpa [evalNode,op,edges] using sub.sound prog depth c rd wr own same bindings plain)
        | _ => throw "标记节点需要一个子节点"
      | _ => throw ("没有行效果规则：" ++ (Lean.toJson node.op).compress)

structure Checked (prog : Loaded) (scope : Scope) (owner : Id) (body : Body) (key : String) where
  effects : Effects
  sort : RowSort
  confined : ∀ depth c rd wr, c.owner = owner → c.body = body → Scoped rd wr scope c →
    Confined rd wr (eval prog depth c key) (Holds rd wr sort)

def checkBody (prog : Loaded) (scope : Scope) (owner : Id) (body : Body) (key : String) :
    Check (Checked prog scope owner body key) := do
  let judgment ← infer scope owner body (body.nodes.length+1) key
  if plain : body.nodes.all (fun n => !judgment.anchors.contains n.key || (bare prog owner n).isEmpty) then
    return ⟨judgment.effects, judgment.sort, fun depth c rd wr own same bindings =>
      judgment.sound prog depth c rd wr own same bindings (by
        intro n member anchor; have hit := List.all_eq_true.mp plain n member
        simpa [anchor] using hit)⟩
  else throw "节点上有尚未推导行效果的补丁"

private def child (body : Body) (node : Node) (index : Nat) : Check Node := do
  let edge ← need node.edges[index]? "查询骨架缺少子节点"
  body.get edge.child

def isQuery : Op → Bool
  | .query _ | .openCursor (.rows ..) => true
  | _ => false

structure LoopBody where
  key : String
  scope : Scope
  header : List Node

def extract (body : Body) (openNode : Node) : Check LoopBody := do
  let [binder] := body.nodes.filter (fun n => n.edges.head?.any (·.child == openNode.key) &&
      (match n.op with | .bind _ => true | _ => false)) | throw "游标没有唯一的绑定"
  let .bind cursor := binder.op | throw "缺少游标绑定"
  let loop ← child body binder 1
  require (loop.op == .loop && loop.edges.length == 1 && binder.edges.length == 2 && openNode.edges.isEmpty) "查询骨架不是标准循环"
  let head ← child body loop 0
  match openNode.op, head.op with
  | .query _, .bind row =>
    let advance ← child body head 0; let dispatch ← child body head 1
    let cursorRead ← child body advance 0; let rowRead ← child body dispatch 0
    let exitNode ← child body dispatch 1; let item ← child body dispatch 2; let miss ← child body dispatch 3
    require (advance.op == .advance && cursorRead.op == .local cursor.key && rowRead.op == .local row.key &&
      dispatch.op == .matchOn [.literal .null,.any] && exitNode.op == .brk 0 && miss.op == .miss &&
      head.edges.length == 2 && advance.edges.length == 1 && dispatch.edges.length == 4) "无法确认逐行分支"
    return ⟨item.key,[],[openNode,binder,loop,head,advance,dispatch,cursorRead,rowRead,exitNode,miss]⟩
  | .openCursor (.rows terms false), .advanceRow pat slots =>
    let cursorRead ← child body head 0; let item ← child body head 1; let exitNode ← child body head 2
    require (cursorRead.op == .local cursor.key && head.edges.length == 3 && exitNode.op == .brk 0) "无法确认游标来源或行尾退出"
    let scope ← match pat,slots,terms with
      | .any,[],_ => pure []
      | .tuple [.any,.bind key],[slot],[(_,term)] => do
        require (slot.key == key && ((term == .write && slot.mode == .inout) || (term == .read && slot.mode == .ref))) "组件项不是匹配方式的行引用"
        pure [(key,term == .write)]
      | _,_,_ => throw "未推导该行模式的绑定来源"
    return ⟨item.key,scope,[openNode,binder,loop,head,cursorRead,exitNode]⟩
  | .openCursor (.rows _ true), _ => throw "配对可能在两行中使用同一实体"
  | _,_ => throw "未识别的查询骨架"

def checkLoop (prog : Loaded) (owner : Id) (body : Body) (openNode : Node) :
    Check ((row : LoopBody) × Checked prog row.scope owner body row.key) := do
  let row ← extract body openNode
  require (row.header.all (fun n => (bare prog owner n).isEmpty)) "查询骨架含有补丁"
  return ⟨row,← checkBody prog row.scope owner body row.key⟩

theorem checkedLoop_frame (_result : checkLoop prog owner body openNode = .ok cert)
    (own : c.owner = owner) (same : c.body = body) (bindings : Scoped rd wr cert.1.scope c) :
    Finished wr (Holds rd wr cert.2.sort) state (eval prog depth c cert.1.key state) := by
  exact confined_frame (cert.2.confined depth c rd wr own same bindings) state

theorem checkedLoop_agree (_result : checkLoop prog owner body openNode = .ok cert)
    (own : c.owner = owner) (same : c.body = body) (bindings : Scoped rd wr cert.1.scope c)
    (agree : Agree rd wr left right) :
    SameOutcome rd wr (eval prog depth c cert.1.key left) (eval prog depth c cert.1.key right) :=
  confined_agree (cert.2.confined depth c rd wr own same bindings) agree

private theorem pure_then {value : α} {next : α → Eval β} :
    ((pure value : Eval α) >>= next) = next value := rfl

theorem column_entry (slot : Slot) (mode : (slot.mode == .val) = false)
    (edge : node.edges[1]? = some bodyEdge) (fields : tupleFields ty = some [first,second]) :
    enterCursorRow prog ev c node (depth+2) ty (.tuple [.any,.bind slot.key]) [slot]
      (.tuple [.datum (.val entity),.datum (.loc loc)]) =
    ev {c with addresses := (slot.key,loc) :: c.addresses} bodyEdge.child := by
  unfold enterCursorRow
  simp [RowItem.bindings,fields,checkedAt,need,pure_then,List.mapM,List.mapM.loop,mode,edge,List.lookup]

theorem form_column {id : Id} (term : QueryTerm) (required : term = .read ∨ term = .write)
    (column : candidate.2.lookup id = some root) (formed : state.machines.form root [] = some loc) :
    formRow owner node [(id,term)] candidate state =
      .done (.ok (.tuple [.datum (.val (basic candidate.1)),.datum (.loc loc)])) state := by
  rcases required with rfl | rfl <;>
    simp [formRow,column,need,checkedAt,positionAt,Heap.perform,formed,readWork,
      bind, ExceptT.bind, ExceptT.bindCont, ExceptT.mk, Segment.bind, pure, ExceptT.pure]

theorem live_column {id : Id} (live : candidateLive state terms candidate = true)
    (column : candidate.2.lookup id = some root) (formed : state.machines.form root [] = some loc) :
    state.components.lookup (candidate.1,id) = some loc.root := by
  letI : LawfulBEq Id := {
    rfl := by intro a; cases a; change (_ && _) = true; simp
    eq_of_beq := by intro a b eqn; cases a; cases b; change (_ && _) = true at eqn; simp at eqn; obtain ⟨rfl,rfl⟩ := eqn; rfl}
  have checks := (Bool.and_eq_true_iff.mp live).2
  obtain ⟨before,after,split,_⟩ := List.lookup_eq_some_iff.mp column
  have member : (id,root) ∈ candidate.2 := by simp [split]
  have same := List.all_eq_true.mp checks _ member
  unfold Machines.form capture at formed
  simp only [Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,Option.some.injEq] at formed
  obtain ⟨_,_,_,_,_,_,rfl⟩ := formed
  exact beq_iff_eq.mp same

private theorem column_scoped {loc : Loc} {slot : Slot} {c : Cursor} (column : rd loc.root) :
    Scoped rd (fun root => flag = true ∧ rd root) [(slot.key,flag)]
      {c with addresses := (slot.key,loc)::c.addresses} := by
  intro key mutable pos owned bound
  by_cases same : key = slot.key
  · subst key; simp [List.lookup] at owned bound; subst mutable; subst pos
    exact ⟨column,fun yes => ⟨yes,column⟩⟩
  · simp [List.lookup,beq_eq_false_iff_ne.mpr same] at owned

theorem column_frame {id : Id} (cert : Checked prog [(slot.key,flag)] c.owner c.body bodyEdge.child)
    (mode : (slot.mode == .val) = false) (edge : node.edges[1]? = some bodyEdge)
    (fields : tupleFields ty = some [first,second]) (column : state.components.lookup (entity,id) = some loc.root) :
    Finished (fun root => flag = true ∧ state.components.lookup (entity,id) = some root)
      (Holds (fun root => state.components.lookup (entity,id) = some root)
        (fun root => flag = true ∧ state.components.lookup (entity,id) = some root) cert.sort) state
      (enterCursorRow prog (eval prog fuel) c node (depth+2) ty (.tuple [.any,.bind slot.key]) [slot]
        (.tuple [.datum (.val (basic entity)),.datum (.loc loc)]) state) := by
  rw [column_entry slot mode edge fields]
  exact confined_frame (cert.confined fuel {c with addresses := (slot.key,loc)::c.addresses}
    _ _ rfl rfl (column_scoped column)) state

theorem column_agree {id : Id} (cert : Checked prog [(slot.key,flag)] c.owner c.body bodyEdge.child)
    (mode : (slot.mode == .val) = false) (edge : node.edges[1]? = some bodyEdge)
    (fields : tupleFields ty = some [first,second]) (column : left.components.lookup (entity,id) = some loc.root)
    (agree : Agree (fun root => left.components.lookup (entity,id) = some root)
      (fun root => flag = true ∧ left.components.lookup (entity,id) = some root) left right) :
    let run := enterCursorRow prog (eval prog fuel) c node (depth+2) ty (.tuple [.any,.bind slot.key]) [slot]
      (.tuple [.datum (.val (basic entity)),.datum (.loc loc)])
    SameOutcome (fun root => left.components.lookup (entity,id) = some root)
      (fun root => flag = true ∧ left.components.lookup (entity,id) = some root) (run left) (run right) := by
  dsimp only
  rw [column_entry slot mode edge fields]
  exact confined_agree (cert.confined fuel {c with addresses := (slot.key,loc)::c.addresses}
    _ _ rfl rfl (column_scoped column)) agree

end Faux.Core.RowEffects
