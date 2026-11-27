import Faux.MachineBoundary

namespace Faux.B

def ExitWT (api : Interface) : Exit → Prop
  | .more task heap _ => TaskWT api task ∧ HasType heap.value api.root
  | .suspend task => TaskWT api task
  | .done | .fault _ => True

theorem args_pending {rev : Env} {pairs : List (Mode × Term)} (envOK : EnvWT api env ctx)
    (call : CallWT api fn (prior ++ params) effects result) (inc : ∀ e ∈ effects, e ∈ row)
    (prep : Prepared api rev.reverse moves prior) (ms : pairs.map Prod.fst = params.map Param.mode)
    (args : ChecksArgs api ctx row (pairs.map Prod.snd) params owned post)
    (stack : StackWT api ks ⟨result,row,post⟩ ⟨.data ty,outer,finalDelta⟩) (closed : ClosedRow outer) :
    TaskWT api (match (generalizing := false) pairs with
      | [] => ⟨.invoke fn rev.reverse moves,ks,owned⟩
      | (mode,term) :: rest => ⟨.eval term env,.arg fn mode rest env rev moves :: ks,owned⟩) := by
  cases pairs with
  | nil => cases args; exact ⟨_,_,_,_,.invoke (by simpa using call) inc prep,stack,closed⟩
  | cons pair rest => obtain ⟨mode,term⟩ := pair; cases args with | cons first pass tail _ =>
      simp only [List.map_cons,List.cons.injEq] at ms
      exact ⟨_,_,_,_,.eval envOK first,.cons (ms.1 ▸ FrameWT.arg envOK call inc prep pass ms.2 tail) stack,closed⟩

theorem eval_exit (task : TaskWT api ⟨.eval term env,ks,owned⟩) (heapOK : HasType tx.work.heap.value api.root) :
    ExitWT api (runSegment program ⟨tx,⟨.eval term env,ks,owned⟩,box⟩) := by
  obtain ⟨_,_,_,_,ctrl,stack,closed⟩ := task
  cases ctrl with
  | projectFn comp _ => exact ⟨⟨_,_,_,_,.ret (.projector comp),stack,closed⟩,heapOK⟩
  | eval envOK termOK => cases termOK with
    | lit ht => exact ⟨⟨_,_,_,_,.ret (.data ht),stack,closed⟩,heapOK⟩
    | name key => exact ⟨⟨_,_,_,_,.ret (.name rfl),stack,closed⟩,heapOK⟩
    | var found => obtain ⟨arg,hit,ht⟩ := aligned_lookup envOK found
                   simpa [runSegment,hit,ExitWT] using And.intro (show TaskWT api ⟨.ret arg,ks,owned⟩ from ⟨_,_,_,_,.ret ht,stack,closed⟩) heapOK
    | fn sig => exact ⟨⟨_,_,_,_,.ret (.fn sig),stack,closed⟩,heapOK⟩
    | root => simp only [runSegment,Id.run,pure]; split
              · rename_i hit; obtain ⟨root,path,_⟩ := capture_ok hit
                exact ⟨⟨_,_,_,_,.ret (.place root (path ▸ PathType.root)),stack,closed⟩,heapOK⟩
              · trivial
    | project comp read arg => exact ⟨⟨_,_,_,_,.projectFn comp envOK,.cons (.projectCallee envOK read arg) stack,closed⟩,heapOK⟩
    | bind rhs body => exact ⟨⟨_,_,_,_,.eval envOK rhs,.cons (.bind envOK body) stack,closed⟩,heapOK⟩
    | cond test yes no => exact ⟨⟨_,_,_,_,.eval envOK test,.cons (.branch envOK yes no) stack,closed⟩,heapOK⟩
    | call target args inc => exact ⟨⟨_,_,_,_,.eval envOK target,.cons (.callee envOK args inc) stack,closed⟩,heapOK⟩
    | yieldTask => exact ⟨_,_,_,_,.ret (.data (.basic 0)),stack,closed⟩
    | handle mem op body clause => exact ⟨⟨_,_,_,_,.eval envOK body,.cons (.handler mem op envOK clause) stack,closed⟩,heapOK⟩

theorem ret_exit (decls : ProgramWT api program) (task : TaskWT api ⟨.ret arg,ks,owned⟩)
    (slots : SlotsSound tx.work.heap) (heapOK : HasType tx.work.heap.value api.root) :
    ExitWT api (runSegment program ⟨tx,⟨.ret arg,ks,owned⟩,box⟩) := by
  obtain ⟨_,ty,outer,finalDelta,ctrl,frames,closed⟩ := task
  cases ctrl with | ret ht => cases frames with
    | nil => cases ht; trivial
    | cons frame stack => cases frame with
      | bind env body => exact ⟨⟨_,_,_,_,.eval (.cons ht env) body,stack,closed⟩,heapOK⟩
      | branch env yes no => cases ht; simp only [runSegment,Id.run,pure]; split
                             · split <;> exact ⟨⟨_,_,_,_,.eval env (by assumption),stack,closed⟩,heapOK⟩
                             · trivial
      | handler => exact ⟨⟨_,_,_,_,.ret ht,stack,closed⟩,heapOK⟩
      | resume inner => exact ⟨⟨_,_,_,_,.ret ht,stack_join inner stack,closed⟩,heapOK⟩
      | leave => cases ht with | data val => exact ⟨⟨_,_,_,_,.ret (.data val),stack,closed⟩,heapOK⟩
      | projectCallee env read term => cases ht with | projector comp =>
          exact ⟨⟨_,_,_,_,.eval env term,.cons (.arg (prior := []) env (.project comp) (by simpa using read)
            ⟨.nil,rfl⟩ .forward rfl .nil) stack,closed⟩,heapOK⟩
      | @callee env ctx row terms mid post sig envOK args inc => cases ht with | fn fnOK =>
          have len : terms.length = (sig.params.map Param.mode).length := by simpa using args_length args
          let pairs := (sig.params.map Param.mode).zip terms
          have pending := args_pending (pairs := pairs) (rev := []) (prior := []) envOK (.plain fnOK) inc
            ⟨.nil,rfl⟩ (List.map_fst_zip (by omega)) (by rwa [List.map_snd_zip (by omega)]) stack closed
          simp [runSegment,has_modes decls fnOK,len]
          generalize eq : (sig.params.map Param.mode).zip terms = stream
          unfold pairs at pending; rw [eq] at pending; cases stream <;> exact ⟨pending,heapOK⟩
      | @arg env ctx fn prior param remaining effects result row moves input mid nextDelta post rest rev envOK call inc prep pass ms tail =>
          have nextTask {operand sent} (ready : Prepared api (operand :: rev).reverse sent (prior ++ [param])) :=
            args_pending envOK (by simpa [List.append_assoc] using call : CallWT api fn ((prior ++ [param]) ++ remaining) effects result)
              inc ready ms tail stack closed
          cases pass <;> cases ht
          case value.data ht => exact ⟨nextTask (prepared_snoc prep (.data ht)),heapOK⟩
          case forward.place root path => exact ⟨nextTask (prepared_snoc prep (.place root path)),heapOK⟩
          case snapshot.place path =>
            simp only [runSegment,Param.mode,Id.run,pure]; split
            · rename_i hit; exact ⟨nextTask (prepared_snoc prep (.data (resolve_typed slots heapOK path hit))),heapOK⟩
            · trivial
          case move.name move num =>
            have hit := transfer_sound.mpr move
            have typed := nextTask (prepared_snoc prep (.name num))
            cases rest <;> simpa [runSegment,Param.mode,num,hit,ExitWT,sentNames] using And.intro typed heapOK

theorem edit_heap_typed {heap updated : Exec} {loc : Loc} (heapOK : HasType heap.value ty) (legal : LegalEdit ty ⟨loc.path,action⟩)
    (hit : heap.checkedApply root loc action = some updated) : HasType updated.value ty := by
  unfold Exec.checkedApply at hit
  cases read : heap.resolve root loc <;> simp [read] at hit
  cases compiled : compileEdit ⟨loc.path,action⟩ heap.value <;> simp [compiled] at hit
  subst updated; exact transition_typed heapOK legal

theorem invoke_exit (decls : ProgramWT api program) (task : TaskWT api ⟨.invoke fn args moves,ks,owned⟩)
    (slots : SlotsSound tx.work.heap) (heapOK : HasType tx.work.heap.value api.root) :
    ExitWT api (runSegment program ⟨tx,⟨.invoke fn args moves,ks,owned⟩,box⟩) := by
  obtain ⟨_,ty,outer,finalDelta,ctrl,stack,closed⟩ := task
  cases ctrl with | invoke call inc prep =>
    obtain ⟨env,rfl⟩ := prep
    cases call with
    | project comp => cases env with | cons arg rest => cases rest; cases arg with | place root path =>
        simp only [runSegment,Id.run,pure]; repeat' split
        all_goals first | trivial | (rename_i hit; obtain ⟨r,p,_⟩ := capture_ok (project_captured hit); exact ⟨⟨_,_,_,_,.ret (.place r (p ▸ path_snoc path comp)),stack,closed⟩,heapOK⟩)
    | plain sig =>
      cases sig
      case user found =>
        obtain ⟨decl,hit,_,post,body⟩ := aligned_lookup decls found
        simp [runSegment,hit]; split
        · trivial
        · exact ⟨⟨_,_,_,_,.eval env body,.cons (.leave inc) stack,closed⟩,heapOK⟩
      case count => cases env; exact ⟨⟨_,_,_,_,.ret (.data (.basic _)),stack,closed⟩,heapOK⟩
      all_goals cases env <;> rename_i first tail <;> cases first <;> cases tail
      case' plus.cons.data.cons => rename_i second rest; cases second; cases rest
      case' divide.cons.data.cons => rename_i second rest; cases second; cases rest
      case' write.cons.place.cons => rename_i second rest; cases second; cases rest
      case op.cons.data.nil =>
        rename_i name input output opSig val ht
        have available := typed_op_has_handler (api := api) (stack := ks) (owned := owned) (moves := [])
          (args := [.data val]) (name := name) ⟨_,_,_,_,.invoke (.plain (.op opSig)) inc ⟨.cons (.data ht) .nil,rfl⟩,stack,closed⟩
        obtain ⟨clause,env,outerKs,hit⟩ := handler_search available
        obtain ⟨_,_,inner,handler,outerStack⟩ := nearest_handler_cut stack hit
        cases handler with | handler mem opSig' envOK clauseOK =>
          rw [opSig] at opSig'; cases opSig'
          simp [runSegment,conflicts,hit,ExitWT]
          exact ⟨⟨_,_,_,_,.eval (.cons (.data ht) envOK) (clauseOK owned),
            .cons (.resume (stack_join inner (.cons (.handler mem opSig envOK clauseOK) .nil))) outerStack,closed⟩,heapOK⟩
      all_goals simp only [runSegment,Id.run,pure]; repeat' split
      all_goals first | trivial | exact ⟨⟨_,_,_,_,.ret (.data (.basic _)),stack,closed⟩,heapOK⟩ | skip
      all_goals try exact ⟨⟨_,_,_,_,.ret (.data (resolve_typed slots heapOK (by assumption) (by assumption))),stack,closed⟩,heapOK⟩
      all_goals try exact ⟨⟨_,_,_,_,.ret (.data (.basic 0)),stack,closed⟩,edit_heap_typed heapOK ⟨_,by assumption,by first | assumption | exact .assign (by assumption)⟩ (by assumption)⟩
      rename_i loc root path _
      cases hit : tx.work.heap.resolve 0 loc with
      | none => exact ⟨⟨_,_,_,_,.ret (.data (.arm (by change ["none","some"].Nodup; decide) (by simp) (.basic 0))),stack,closed⟩,heapOK⟩
      | some val => exact ⟨⟨_,_,_,_,.ret (.data (.arm (by change ["none","some"].Nodup; decide) (by simp) (resolve_typed slots heapOK path hit))),stack,closed⟩,heapOK⟩

theorem segment_exit (decls : ProgramWT api program) (typed : SegmentWT api seg) (tracked : Tracked (.running seg)) :
    ExitWT api (runSegment program seg) := by
  cases tracked with | running logs _ =>
    obtain ⟨tx,⟨ctrl,ks,owned⟩,box⟩ := seg
    have slots := model_slots_sound logs.2.1
    cases ctrl with
    | eval => exact eval_exit typed.2 typed.1.2.1.1
    | ret => exact ret_exit decls typed.2 slots typed.1.2.1.1
    | invoke => exact invoke_exit decls typed.2 slots typed.1.2.1.1

theorem config_preservation (src : ConfigWT api c ∧ Inv c) (one : step c = .next obs dst) : ConfigWT api dst := by
  obtain ⟨program,phase,inputs⟩ := c
  obtain ⟨⟨decls,roots,phaseOK⟩,tracked,_,_⟩ := src
  cases phase with
  | faulted => contradiction
  | boundary store =>
    cases inputs <;> simp [step] at one
    obtain ⟨rfl,rfl⟩ := one
    refine ⟨decls,roots,phaseOK,⟨phaseOK.1,by simp⟩,?_⟩
    intro job mem; simp at mem; rcases mem with ⟨task,mem,rfl⟩ | ⟨term,mem,rfl⟩
    · exact phaseOK.2 _ mem
    · exact roots _ (by simp) _ mem
  | schedule tx =>
    obtain ⟨saved,work,jobs⟩ := tx
    obtain ⟨savedOK,workOK,jobsOK⟩ := phaseOK
    cases jobs with
    | nil => cases one; exact ⟨decls,fun _ mem => roots _ (List.mem_of_mem_drop mem),workOK⟩
    | cons job rest =>
      have head := jobsOK job (by simp)
      have tailOK : TxWT api ⟨saved,work,rest⟩ := ⟨savedOK,workOK,fun j mem => jobsOK j (.tail _ mem)⟩
      cases job with
      | wake => cases one; exact ⟨decls,roots,tailOK,head⟩
      | start => cases one; obtain ⟨_,_,_,term,closed⟩ := head; exact ⟨decls,roots,tailOK,_,_,_,_,.eval .nil term.1,.nil,closed⟩
  | running seg =>
    have exitOK := segment_exit decls phaseOK tracked
    obtain ⟨⟨savedOK,workOK,jobsOK⟩,_⟩ := phaseOK
    cases hit : runSegment program seg <;> simp [step,hit,finish] at one <;> obtain ⟨rfl,rfl⟩ := one <;> rw [hit] at exitOK
    case more => exact ⟨decls,roots,⟨savedOK,⟨exitOK.2,workOK.2⟩,jobsOK⟩,exitOK.1⟩
    case done => exact ⟨decls,roots,savedOK,workOK,jobsOK⟩
    case fault => exact ⟨decls,roots,savedOK⟩
    case suspend =>
      refine ⟨decls,roots,savedOK,⟨workOK.1,?_⟩,jobsOK⟩
      intro task mem; simp at mem; rcases mem with old | rfl
      · exact workOK.2 _ old
      · exact exitOK

theorem trace_sound (start : ConfigWT api c ∧ Inv c) (path : Trace n c events last) :
    (ConfigWT api last ∧ Inv last) ∧ ∀ reason, .fault reason ∈ events → SpecFault reason := by
  induction path with
  | zero => exact ⟨start,by simp⟩
  | cons one _ ih =>
    obtain ⟨lastOK,faults⟩ := ih ⟨config_preservation start one,inv_step start.2 one⟩
    refine ⟨lastOK,fun reason mem => ?_⟩
    rcases List.mem_cons.mp mem with rfl | later
    · exact step_fault_class start.1 one
    · exact faults _ later

theorem woven_sound (closed : Aligned (W.ClosedDecl api (W.ordered ps)) s api.functions)
    (ok : W.weave s ps = .ok program) (ht : HasType val api.root)
    (roots : ∀ frame ∈ inputs, ∀ term ∈ frame, RootWT api term)
    (path : Trace n ⟨program,.boundary ⟨.init val,[],[],0⟩,inputs⟩ events last) :
    (ConfigWT api last ∧ Inv last) ∧ ∀ reason, .fault reason ∈ events → SpecFault reason :=
  trace_sound ⟨(woven_initial closed ok ht roots path).1,inv_initial ..⟩ path

end Faux.B
