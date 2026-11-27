import Faux.Typing
import Faux.Ownership

namespace Faux.B

def Param.sort : Param → SortB
  | .value ty => .data ty | .place ty => .place ty | .consume name => .name name

inductive ArgWT (api : Interface) : Arg → SortB → Prop where
  | data : HasType value ty → ArgWT api (.data value) (.data ty)
  | name : number value = some key → ArgWT api (.data value) (.name key)
  | place : loc.root = 0 → PathType api.root loc.path ty → ArgWT api (.loc loc) (.place ty)
  | fn : HasSig api fn sig → ArgWT api (.fn fn) (.fn sig)
  | projector : Component base part child → ArgWT api (.fn (.project part)) (.projector part base child)

inductive Aligned (rel : α → β → Prop) : List α → List β → Prop where
  | nil : Aligned rel [] []
  | cons : rel x y → Aligned rel xs ys → Aligned rel (x :: xs) (y :: ys)

abbrev EnvWT (api : Interface) := Aligned (ArgWT api)

def DeclWT (api : Interface) (decl : Decl) (sig : Signature) :=
  decl.modes = sig.params.map Param.mode ∧ ∃ post,
  Checks api (sig.params.map Param.sort) sig.effects decl.body (.data sig.result)
    (sig.params.filterMap fun | .consume key => some key | _ => none).reverse post

def ProgramWT (api : Interface) (program : Program) := Aligned (DeclWT api) program api.functions

def LeastRow (api : Interface) (env : List SortB) (row : Row) (term : Term)
    (sort : SortB) (pre post : Delta) := Checks api env row term sort pre post ∧
    ∀ other, Checks api env other term sort pre post → ∀ eff ∈ row, eff ∈ other

inductive CallWT (api : Interface) : Prim → List Param → Row → SortB → Prop where
  | plain : HasSig api fn sig → CallWT api fn sig.params sig.effects (.data sig.result)
  | project : Component base part child → CallWT api (.project part) [.place base] [.read] (.place child)

def sentNames (params : List Param) := params.filterMap fun | .consume key => some key | _ => none

def Prepared (api : Interface) (args : Env) (moves : Delta) (params : List Param) :=
  EnvWT api args (params.map Param.sort) ∧ moves = (sentNames params).reverse

structure Port where
  sort : SortB
  row : Row
  delta : Delta

inductive ControlWT (api : Interface) (owned : Delta) : Control → Port → Prop where
  | projectFn : Component base part child → EnvWT api env ctx →
    ControlWT api owned (.eval (.fn (.project part)) env) ⟨.projector part base child,row,owned⟩
  | eval : EnvWT api env ctx → Checks api ctx row term sort owned post →
    ControlWT api owned (.eval term env) ⟨sort,row,post⟩
  | ret : ArgWT api arg sort → ControlWT api owned (.ret arg) ⟨sort,row,owned⟩
  | invoke : CallWT api fn params effects sort → (∀ eff ∈ effects, eff ∈ row) →
    Prepared api args moves params → ControlWT api owned (.invoke fn args moves) ⟨sort,row,owned⟩

mutual
inductive FrameWT (api : Interface) : K → Port → Port → Prop where
  | bind : EnvWT api env ctx → Checks api (input :: ctx) row body result mid post →
    FrameWT api (.bind body env) ⟨input,row,mid⟩ ⟨result,row,post⟩
  | branch : EnvWT api env ctx → Checks api ctx row yes result mid post → Checks api ctx row no result mid post →
    FrameWT api (.branch yes no env) ⟨.data .basic,row,mid⟩ ⟨result,row,post⟩
  | callee : EnvWT api env ctx → ChecksArgs api ctx row args sig.params mid post →
    (∀ eff ∈ sig.effects, eff ∈ row) → FrameWT api (.callee args env) ⟨.fn sig,row,mid⟩ ⟨.data sig.result,row,post⟩
  | projectCallee : EnvWT api env ctx → Effect.read ∈ row → Checks api ctx row term (.place base) mid post →
    FrameWT api (.callee [term] env) ⟨.projector part base child,row,mid⟩ ⟨.place child,row,post⟩
  | arg : EnvWT api env ctx → CallWT api fn (prior ++ param :: remaining) effects result →
    (∀ eff ∈ effects, eff ∈ row) → Prepared api rev.reverse moves prior →
    Pass row param input mid nextDelta → rest.map Prod.fst = remaining.map Param.mode →
    ChecksArgs api ctx row (rest.map Prod.snd) remaining nextDelta post →
    FrameWT api (.arg fn param.mode rest env rev moves) ⟨input,row,mid⟩ ⟨result,row,post⟩
  | leave : (∀ eff ∈ inner, eff ∈ outer) → FrameWT api (.leave caller) ⟨.data result,inner,post⟩ ⟨.data result,outer,caller⟩
  | handler : name ∈ api.handlers → api.operations name = some (input,output) → EnvWT api env ctx →
    (∀ delta, Checks api (.data input :: ctx) row clause (.data output) delta delta) →
    FrameWT api (.handler name clause env) ⟨result,.op name :: row,post⟩ ⟨result,row,post⟩
  | resume : StackWT api inner ⟨.data result,source,delta⟩ dest →
    FrameWT api (.continueWith inner) ⟨.data result,dest.row,delta⟩ dest
inductive StackWT (api : Interface) : List K → Port → Port → Prop where
  | nil : StackWT api [] port port
  | cons : FrameWT api frame port mid → StackWT api tail mid dest → StackWT api (frame :: tail) port dest
end

def ClosedRow (row : Row) := ∀ name, Effect.op name ∉ row
def TaskWT (api : Interface) (task : Task) := ∃ port result row post,
  ControlWT api task.owned task.control port ∧ StackWT api task.stack port ⟨.data result,row,post⟩ ∧ ClosedRow row
def RootWT (api : Interface) (term : Term) := ∃ result row post,
  LeastRow api [] row term (.data result) [] post ∧ ClosedRow row
def StoreWT (api : Interface) (store : Store) := HasType store.heap.value api.root ∧ ∀ task ∈ store.sleeping, TaskWT api task
def TxWT (api : Interface) (tx : Tx) := StoreWT api tx.checkpoint ∧ StoreWT api tx.work ∧ ∀ job ∈ tx.jobs,
  match job with | .start term => RootWT api term | .wake task => TaskWT api task
def SegmentWT (api : Interface) (seg : Segment) := TxWT api seg.tx ∧ TaskWT api seg.task
def ConfigWT (api : Interface) (config : Config) := ProgramWT api config.program ∧
  (∀ frame ∈ config.inputs, ∀ term ∈ frame, RootWT api term) ∧ match config.phase with
  | .boundary store | .faulted store _ => StoreWT api store
  | .schedule tx => TxWT api tx
  | .running seg => SegmentWT api seg

private theorem frame_effect (typed : FrameWT api frame src dst) (effect : Effect.op name ∈ src.row) :
    matchesHandler name frame ∨ Effect.op name ∈ dst.row := by
  cases typed <;> simp_all [matchesHandler] <;> grind

private theorem stack_effect (typed : StackWT api stack src dst) (effect : Effect.op name ∈ src.row) :
    stack.any (matchesHandler name) ∨ Effect.op name ∈ dst.row := by
  cases typed with
  | nil => exact Or.inr effect
  | cons head rest =>
    rcases frame_effect head effect with match_ | forwarded
    · exact Or.inl (by simp [match_])
    · have tail := stack_effect rest forwarded; simp_all; grind
termination_by stack.length

theorem typed_op_has_handler (task : TaskWT api ⟨.invoke (.op name) args moves,stack,owned⟩) :
    stack.any (matchesHandler name) := by
  obtain ⟨port,_,_,_,ctrl,frames,closed⟩ := task
  cases ctrl with | invoke sig effects _ =>
    cases sig with | plain fn => cases fn; exact (stack_effect frames (effects _ (.head _))).resolve_right (closed _)

theorem handler_search {stack : List K} (present : stack.any (matchesHandler name)) : ∃ clause env outer,
    stack.dropWhile (!matchesHandler name ·) = .handler name clause env :: outer := by
  induction stack with
  | nil => contradiction
  | cons head tail ih =>
    by_cases found : matchesHandler name head
    · cases head <;> simp_all [matchesHandler]
    · simp [found] at present; simpa [List.dropWhile_cons,found] using ih (by simpa using present)

theorem typed_consume_available (task : TaskWT api
    ⟨.ret (.data val),.arg fn .consume rest env rev moves :: tail,owned⟩) :
    ∃ key left, number val = some key ∧ transfer owned key = some left := by
  obtain ⟨port,_,_,_,ctrl,frames,_⟩ := task
  cases ctrl with | ret arg =>
    cases frames with | cons first _ =>
      generalize eq : Mode.consume = mode at first
      cases first with | arg _ _ _ _ pass _ _ =>
        cases pass <;> cases eq
        cases arg; exact ⟨_,_,by assumption,transfer_sound.mpr (by assumption)⟩

def SpecFault : Fault → Prop
  | .invalidLocation | .overlappingInout | .zeroDivisor => True
  | .badCall | .spent | .unhandled => False

theorem no_spent_or_unhandled (typed : TaskWT api seg.task) (program : Program) :
    runSegment program seg ≠ .fault .spent ∧ runSegment program seg ≠ .fault .unhandled := by
  obtain ⟨tx,⟨ctrl,stack,owned⟩,box⟩ := seg
  cases ctrl with
  | eval term env => cases term <;> simp only [runSegment,Id.run,pure] <;> (repeat' split) <;> simp
  | ret arg => cases stack with
    | nil => cases arg <;> simp [runSegment]
    | cons frame tail => cases frame <;> simp only [runSegment,Id.run,pure] <;> (repeat' split) <;> try simp
                         all_goals obtain ⟨key,left,numberOK,transferred⟩ := typed_consume_available typed; grind
  | invoke fn args moves =>
    simp only [runSegment,Id.run,pure]; repeat' split
    all_goals try simp
    all_goals obtain ⟨clause,env,outer,found⟩ := handler_search (typed_op_has_handler typed); grind

-- Now follows from progress, config_preservation, inv_step and step_fault_class:
-- ConfigWT api c → Inv c → Terminal c ∨ ∃ obs dst, step c = .next obs dst ∧
-- ConfigWT api dst ∧ Inv dst ∧ (∀ reason, obs = .fault reason → SpecFault reason).

end Faux.B
