import Faux.Core.Loaded
import Faux.Core.Monomorph

namespace Faux.Core

def checkedWeave (artifacts : List Artifact) : Check Program := do
  -- 规范把「受约束形参的断言、按实际实例判定 impl 冲突、多态递归的有限性」
  -- 列为装载错误（`lang/核心形.md` 第 85–86 行）。`fauxc emit` 不做这步，
  -- `fauxc run` 才做；这里在装载时补上同样的实例闭包检查。
  validateInstances artifacts
  let program ← link artifacts
  verify artifacts program
  let _ ← prepare program (artifacts.flatMap Artifact.patches) (fun _ => true)
  return program

theorem checkedWeave_instances (accepted : checkedWeave artifacts = .ok program) :
    validateInstances artifacts = .ok () := by
  unfold checkedWeave at accepted
  cases valid : validateInstances artifacts with
  | error msg => simp [valid, Bind.bind, Except.bind] at accepted
  | ok result => cases result; rfl

private theorem checkedWeave_checks (accepted : checkedWeave artifacts = .ok program) :
    link artifacts = .ok program ∧ verify artifacts program = .ok () ∧
    ∃ code, prepare program (artifacts.flatMap Artifact.patches) (fun _ => true) = .ok code := by
  unfold checkedWeave at accepted
  cases valid : validateInstances artifacts with
  | error msg => simp [valid, Bind.bind, Except.bind] at accepted
  | ok result =>
    cases result
    cases linked : link artifacts with
    | error msg => simp [valid, linked, Bind.bind, Except.bind] at accepted
    | ok result =>
      cases verified : verify artifacts result with
      | error msg => simp [valid, linked, verified, Bind.bind, Except.bind] at accepted
      | ok done_ =>
        cases ready : prepare result (artifacts.flatMap Artifact.patches) (fun _ => true) with
        | error msg => simp [valid, linked, verified, ready, Bind.bind, Except.bind] at accepted
        | ok code =>
          simp [valid, linked, verified, ready, Bind.bind, Except.bind, pure, Except.pure] at accepted
          subst program
          exact ⟨rfl, verified, code, ready⟩

theorem checkedWeave_linked (accepted : checkedWeave artifacts = .ok program) :
    link artifacts = .ok program := (checkedWeave_checks accepted).1

theorem checkedWeave_verified (accepted : checkedWeave artifacts = .ok program) :
    verify artifacts program = .ok () := (checkedWeave_checks accepted).2.1

theorem checkedWeave_prepared (accepted : checkedWeave artifacts = .ok program) :
    ∃ code, prepare program (artifacts.flatMap Artifact.patches) (fun _ => true) = .ok code :=
  (checkedWeave_checks accepted).2.2

end Faux.Core
