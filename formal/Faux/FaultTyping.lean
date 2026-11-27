import Faux.ConfigTyping

namespace Faux.B

theorem aligned_lookup {xs : List α} {ys : List β} {i : Nat} (rel : Aligned r xs ys)
    (found : ys[i]? = some y) : ∃ x, xs[i]? = some x ∧ r x y := by
  induction rel generalizing i with
  | nil => simp at found
  | cons head _ ih => cases i <;> simp_all

private theorem number_typed (ht : HasType val .basic) : ∃ n, number val = some n := by
  generalize eq : Ty.basic = target at ht
  induction ht <;> cases eq
  case basic n => exact ⟨n,rfl⟩
  case equivalent same ih => obtain ⟨n,found⟩ := ih rfl; exact ⟨n,by unfold number at *; rwa [← (by assumption : SameValue _ _) []]⟩

theorem has_modes (decls : ProgramWT api program) (sig : HasSig api fn signature) :
    modes program fn = some (signature.params.map Param.mode) := by
  cases sig <;> try rfl
  rename_i found; obtain ⟨decl,lookup,typed⟩ := aligned_lookup decls found
  simp [modes,lookup,typed.1]

theorem args_length (checked : ChecksArgs api env row args params pre post) : args.length = params.length := by
  induction args generalizing params pre with
  | nil => cases checked; rfl
  | cons head rest ih => cases checked with | cons _ _ tail => simpa using ih tail

private def Accepts (mode : Mode) : Arg → Prop
  | .loc _ => mode = .value ∨ mode = .inoutArg
  | .data v => mode = .value ∨ (mode = .consume ∧ ∃ n, number v = some n)
  | .fn _ => False

private theorem accepts (typed : ArgWT api arg sort) (pass : Pass row param sort pre post) :
    Accepts param.mode arg := by cases pass <;> cases typed <;> simp_all [Accepts,Param.mode]

private theorem collect_arg (task : TaskWT api
    ⟨.ret arg,.arg fn mode rest env rev moves :: tail,owned⟩) : Accepts mode arg := by
  obtain ⟨_,_,_,_,ctrl,frames,_⟩ := task
  cases ctrl with | ret value => cases frames with | cons frame _ => cases frame with | arg _ _ _ _ pass _ _ => exact accepts value pass

private theorem ret_callee (decls : ProgramWT api program) (task : TaskWT api
    ⟨.ret arg,.callee args env :: tail,owned⟩) : ∃ fn ms, arg = .fn fn ∧ modes program fn = some ms ∧ args.length = ms.length := by
  obtain ⟨_,_,_,_,ctrl,frames,_⟩ := task
  cases ctrl with | ret value => cases frames with | cons frame _ => cases frame with
    | callee _ checked _ => cases value with | fn sig => exact ⟨_,_,rfl,has_modes decls sig,by simpa using args_length checked⟩
    | projectCallee => cases value; exact ⟨_,[.inoutArg],rfl,rfl,rfl⟩

private theorem ret_branch (task : TaskWT api ⟨.ret arg,.branch yes no env :: tail,owned⟩) :
    ∃ v n, arg = .data v ∧ number v = some n := by
  obtain ⟨_,_,_,_,ctrl,frames,_⟩ := task
  cases ctrl with | ret value => cases frames with | cons frame _ => cases frame; cases value with | data ht => obtain ⟨_,ok⟩ := number_typed ht; exact ⟨_,_,rfl,ok⟩

private theorem ret_leave (task : TaskWT api ⟨.ret arg,.leave caller :: tail,owned⟩) : ∃ v, arg = .data v := by
  obtain ⟨_,_,_,_,ctrl,frames,_⟩ := task
  cases ctrl with | ret value => cases frames with | cons frame _ => cases frame; cases value; exact ⟨_,rfl⟩

private theorem ret_done (task : TaskWT api ⟨.ret arg,[],owned⟩) : ∃ v, arg = .data v := by
  obtain ⟨_,_,_,_,ctrl,frames,_⟩ := task
  cases ctrl with | ret value => cases frames; cases value; exact ⟨_,rfl⟩

private def Ready (program : Program) : Prim → Env → Prop
  | .user idx, _ => ∃ decl, program[idx]? = some decl
  | .add, [.data left,.data right] | .divide, [.data left,.data right] =>
    (∃ x, number left = some x) ∧ ∃ y, number right = some y
  | .emit,[.data val] => ∃ n, number val = some n
  | .publicCount,[] | .op _,[.data _] | .write,[.loc _,.data _] | .project _,[.loc _]
  | .edit _,[.loc _] | .read,[.loc _] | .tryRead,[.loc _] => True
  | _,_ => False

private theorem invoke_ready (decls : ProgramWT api program) (task : TaskWT api ⟨.invoke fn args moves,stack,owned⟩) :
    Ready program fn args := by
  obtain ⟨_,_,_,_,ctrl,_,_⟩ := task
  cases ctrl with | invoke call _ prep =>
    obtain ⟨aligned,_⟩ := prep
    cases call with
    | project => cases aligned with | cons arg rest => cases rest; cases arg; trivial
    | plain sig =>
      cases sig
      case user found => obtain ⟨decl,hit,_⟩ := aligned_lookup decls found; exact ⟨_,hit⟩
      case count => cases aligned; trivial
      all_goals cases aligned <;> rename_i first tail <;> cases first <;> cases tail
      all_goals first | trivial | exact number_typed (by assumption) | (rename_i second rest; cases second; cases rest)
      all_goals first | trivial | exact number_typed (by assumption) | exact ⟨number_typed (by assumption),number_typed (by assumption)⟩

private theorem var_bound (task : TaskWT api ⟨.eval (.var idx) env,stack,owned⟩) : ∃ arg, env[idx]? = some arg := by
  obtain ⟨_,_,_,_,ctrl,_,_⟩ := task
  cases ctrl with | eval aligned ht => cases ht with | var found => obtain ⟨_,ok,_⟩ := aligned_lookup aligned found; exact ⟨_,ok⟩

theorem no_bad_call (decls : ProgramWT api program) (typed : TaskWT api seg.task) : runSegment program seg ≠ .fault .badCall := by
  obtain ⟨tx,⟨ctrl,stack,owned⟩,box⟩ := seg
  cases ctrl with
  | eval term env => cases term <;> simp only [runSegment,Id.run,pure] <;> (repeat' split) <;> try simp
                     obtain ⟨_,ok⟩ := var_bound typed; grind
  | ret arg => cases stack with
    | nil => obtain ⟨_,rfl⟩ := ret_done typed; simp [runSegment]
    | cons frame tail => cases frame with
      | callee => obtain ⟨_,_,rfl,ms,arity⟩ := ret_callee decls typed; simp [runSegment,ms,arity]; split <;> simp
      | branch => obtain ⟨_,_,rfl,num⟩ := ret_branch typed; simp [runSegment,num]
      | leave => obtain ⟨_,rfl⟩ := ret_leave typed; simp [runSegment]
      | arg => have valid := collect_arg typed
               simp only [runSegment,Id.run,pure]; repeat' split
               all_goals try simp
               all_goals simp_all [Accepts] <;> grind
      | _ => simp [runSegment]
  | invoke fn args moves => have ready := invoke_ready decls typed
                            simp only [runSegment,Id.run,pure]; repeat' split
                            all_goals try simp
                            all_goals simp_all [Ready] <;> grind

theorem step_fault_class (typed : ConfigWT api c) (one : step c = .next (.fault reason) after_) : SpecFault reason := by
  obtain ⟨program,phase,inputs⟩ := c
  obtain ⟨decls,_,typed⟩ := typed
  cases phase with
  | faulted => contradiction
  | boundary _ => cases inputs <;> simp [step] at one
  | schedule tx => cases jobs : tx.jobs <;> simp [step,jobs] at one
                   rename_i job _; cases job <;> simp at one
  | running seg => have task := typed.2
                   have exclusions := no_spent_or_unhandled task program
                   have bad := no_bad_call decls task
                   cases hit : runSegment program seg <;> simp [step,hit,finish] at one
                   obtain ⟨rfl,rfl⟩ := one; rename_i code; cases code <;> simp_all [SpecFault]

end Faux.B
