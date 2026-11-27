import Faux.FaultTyping
import Faux.WeaveTyping
import Faux.Subtree

namespace Faux.B

def SlotsSound (heap : Exec) := ∀ path, (getSlot path heap.slots).isSome → present heap.value path

theorem model_slots_sound (model : Models heap state) : SlotsSound heap := by
  intro path; rw [model.slots,model.value,birth_present]; exact id

theorem tip_witness (start : Path) (stamp : Nat) (steps : List (Step × Nat)) :
    ∃ token, Occ.mk (start ++ steps.map Prod.fst) token ∈ Occ.mk start stamp :: stepWitnesses start steps := by
  induction steps generalizing start stamp with
  | nil => exact ⟨stamp,by simp⟩
  | cons h tail ih =>
    obtain ⟨s,t⟩ := h
    obtain ⟨tok,ok⟩ := ih (start ++ [s]) t
    exact ⟨tok,List.mem_cons_of_mem _ (by simpa [stepWitnesses,List.append_assoc] using ok)⟩

theorem resolve_typed (slots : SlotsSound heap) (typed : HasType heap.value ty) (path : PathType ty loc.path child)
    (ok : heap.resolve root loc = some val) : HasType val child := by
  obtain ⟨_,valid,rfl⟩ := observe_ok.mp ok
  obtain ⟨token,mem⟩ := tip_witness [] loc.rootStamp loc.steps
  have atTip := valid ⟨loc.path,token⟩ (by simpa [Loc.path,Loc.witnesses] using mem)
  exact (path_rebuild typed path (slots _ (by simp [atTip]))).1

theorem stack_cut (typed : StackWT api (front ++ back) src dest) :
    ∃ middle, StackWT api front src middle ∧ StackWT api back middle dest := by
  induction front generalizing src with
  | nil => exact ⟨src,.nil,typed⟩
  | cons head tail ih => cases typed with | cons frame rest =>
      obtain ⟨mid,left,right⟩ := ih rest; exact ⟨mid,.cons frame left,right⟩

theorem stack_join (left : StackWT api front src middle) (right : StackWT api back middle dest) :
    StackWT api (front ++ back) src dest := by
  induction front generalizing src with
  | nil => cases left; exact right
  | cons head tail ih => cases left with | cons frame rest => exact .cons frame (ih rest)

theorem nearest_handler_cut (typed : StackWT api stack src dest)
    (hit : stack.dropWhile (!matchesHandler op ·) = .handler op clause env :: outer) : ∃ entry exitPort,
    StackWT api (stack.takeWhile (!matchesHandler op ·)) src entry ∧
    FrameWT api (.handler op clause env) entry exitPort ∧ StackWT api outer exitPort dest := by
  have eqn : stack.takeWhile (!matchesHandler op ·) ++ stack.dropWhile (!matchesHandler op ·) = stack := List.takeWhile_append_dropWhile
  rw [hit] at eqn
  obtain ⟨entry,inner,rest⟩ := stack_cut (eqn ▸ typed : StackWT api _ src dest)
  cases rest with | cons frame tail => exact ⟨_,_,inner,frame,tail⟩

theorem aligned_snoc (h : Aligned rel xs ys) (last : rel a b) : Aligned rel (xs ++ [a]) (ys ++ [b]) := by
  induction h with | nil => exact .cons last .nil | cons pair _ ih => exact .cons pair ih

theorem prepared_snoc (before : Prepared api rev.reverse moves prior) (value : ArgWT api arg param.sort) :
    Prepared api (arg :: rev).reverse ((sentNames [param]).reverse ++ moves) (prior ++ [param]) := by
  obtain ⟨aligned,rfl⟩ := before
  exact ⟨by simpa using aligned_snoc aligned value, by simp [sentNames]⟩

namespace Phantom
def api : Interface := ⟨.sequence .basic,[],fun _ => none,[]⟩
def heap : Exec := ⟨sequence [],[],[([],0),([.idx 0],0)]⟩
def store : Store := {heap}
def tx : Tx := ⟨store,store,[]⟩
def place : Loc := ⟨0,[(.idx 0,0)],0⟩
def branch := K.branch (.lit (basic 0)) (.lit (basic 0)) []
def state (ctrl : Control) : Config := ⟨[],.running ⟨tx,⟨ctrl,[branch],[]⟩,[]⟩,[]⟩
def initial := state (.invoke .read [.loc place] [])
def middle := state (.ret (.data []))

theorem store_ok : StoreWT api store := ⟨.sequence (by simp),by simp [store]⟩
theorem initial_ok : ConfigWT api initial := by
  refine ⟨.nil,by simp [initial,state],⟨store_ok,store_ok,by simp [tx]⟩,?_⟩
  refine ⟨⟨.data .basic,[.read],[]⟩,.basic,[.read],[],.invoke (.plain .read) (by simp) ?_,
    .cons (.branch .nil (.lit (.basic 0)) (.lit (.basic 0))) .nil,by simp [ClosedRow]⟩
  exact ⟨.cons (.place rfl (.down .index .root)) .nil,rfl⟩

-- ConfigWT api c → step c = .next obs dst → ConfigWT api dst (false for the original StoreWT).
theorem counterexample : ConfigWT api initial ∧ step initial = .next .silent middle ∧ ¬ ConfigWT api middle := by
  refine ⟨initial_ok,rfl,fun typed => ?_⟩
  exact step_fault_class typed (show step middle = .next (.fault .badCall) ⟨[],.faulted store .badCall,[]⟩ from rfl)
end Phantom

inductive EditIssue | disconnected | precondition deriving DecidableEq, Repr
def diagnoseEdit (heap : Exec) (root : Nat) (loc : Loc) (action : Action) : Except EditIssue Exec := Id.run do
  let some _ := heap.resolve root loc | return .error .disconnected
  let edit := Edit.mk loc.path action
  let some _ := compileEdit edit heap.value | return .error .precondition
  return .ok (heap.apply edit)

theorem diagnose_erases : (diagnoseEdit heap root loc action).toOption = heap.checkedApply root loc action := by
  cases h : heap.resolve root loc <;> cases k : compileEdit ⟨loc.path,action⟩ heap.value <;>
    simp [diagnoseEdit,Exec.checkedApply,h,k,Except.toOption]

theorem precondition_iff : diagnoseEdit heap root loc action = .error .precondition ↔
    (heap.resolve root loc).isSome ∧ compileEdit ⟨loc.path,action⟩ heap.value = none := by
  cases h : heap.resolve root loc <;> cases k : compileEdit ⟨loc.path,action⟩ heap.value <;>
    simp [diagnoseEdit,h,k]

def editDetail (config : Config) : Option EditIssue := do
  let .running seg := config.phase | none
  let (place,action) ← (match seg.task.control with
    | .invoke .write [.loc place,.data val] _ => some (place,.assign val)
    | .invoke (.edit action) [.loc place] _ => some (place,action)
    | _ => none : Option (Loc × Action))
  match diagnoseEdit seg.tx.work.heap 0 place action with
  | .error issue => some issue | .ok _ => none

theorem live_edit_failure : let heap := Exec.init (family [(5,basic 1)]);
    let loc := Loc.mk 0 [] 0; let act := Action.insertKey 5 (basic 3);
    let store : Store := {heap}; let tx : Tx := ⟨store,store,[]⟩;
    let config := Config.mk [] (.running ⟨tx,⟨.invoke (.edit act) [.loc loc] [],[],[]⟩,[]⟩) [];
    LegalAction (.family .basic) act ∧ editDetail config = some .precondition ∧
      step config = .next (.fault .invalidLocation) ⟨[],.faulted store .invalidLocation,[]⟩ :=
  ⟨.insertKey (.basic 3),rfl,rfl⟩

theorem conflict_pair {args : Env} (hit : conflicts args) : ∃ pre gap tail first second,
    args = pre ++ .loc first :: gap ++ .loc second :: tail ∧ overlap first second := by
  induction args with
  | nil => contradiction
  | cons head rest ih =>
    have later (h : conflicts rest) := ih h
    cases head <;> simp only [conflicts,Bool.or_eq_true] at hit
    case data => obtain ⟨pre,gap,tail,a,b,rfl,over⟩ := later hit; exact ⟨_ :: pre,gap,tail,a,b,rfl,over⟩
    case fn => obtain ⟨pre,gap,tail,a,b,rfl,over⟩ := later hit; exact ⟨_ :: pre,gap,tail,a,b,rfl,over⟩
    rcases hit with early | late
    · obtain ⟨other,mem,over⟩ := List.any_eq_true.mp early
      cases other <;> try contradiction
      obtain ⟨gap,tail,rfl⟩ := List.append_of_mem mem
      exact ⟨[],gap,tail,_,_,rfl,over⟩
    · obtain ⟨pre,gap,tail,a,b,rfl,over⟩ := later late; exact ⟨_ :: pre,gap,tail,a,b,rfl,over⟩

theorem residual_conflict (typed : ChecksArgs api ctx row terms params pre post) (hit : conflicts args) :
    staticClash terms params = false ∧ ∃ left gap right first second,
      args = left ++ .loc first :: gap ++ .loc second :: right ∧ overlap first second :=
  ⟨checked_no_static_clash typed,conflict_pair hit⟩

theorem hidden_alias : let ctx := [SortB.place .basic,.place .basic];
    ChecksArgs api ctx [] [.var 0,.var 1] [.place .basic,.place .basic] [] [] ∧
    (∀ l : Loc, conflicts [.loc l,.loc l]) ∧
    staticClash [.root,.call (.fn (.project (.idx 0))) [.root]] [.place (.sequence .basic),.place .basic] = true := by
  exact ⟨.cons (.var rfl) .forward (.cons (.var rfl) .forward .nil rfl) rfl,
    fun l => by simpa [conflicts] using structural_prefix_overlap (left := l) (right := l) (by rfl) (by rfl) (by simp),rfl⟩

theorem woven_initial (closed : Aligned (W.ClosedDecl api (W.ordered ps)) s api.functions)
    (ok : W.weave s ps = .ok program) (ht : HasType val api.root)
    (roots : ∀ frame ∈ inputs, ∀ term ∈ frame, RootWT api term)
    (path : Trace n ⟨program,.boundary ⟨.init val,[],[],0⟩,inputs⟩ events last) :
    ConfigWT api ⟨program,.boundary ⟨.init val,[],[],0⟩,inputs⟩ ∧ Inv last :=
  ⟨⟨W.weave_preserves closed ok,roots,ht,by simp⟩,inv_trace (inv_initial ..) path⟩

end Faux.B
