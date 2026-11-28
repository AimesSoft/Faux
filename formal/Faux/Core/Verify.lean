import Faux.Core.Loaded

namespace Faux.Core

def checkedWeave (artifacts : List Artifact) : Check Program := do
  let program ← link artifacts
  verify artifacts program
  let _ ← prepare program (artifacts.flatMap Artifact.patches) (fun _ => true)
  return program

private theorem checkedWeave_checks (accepted : checkedWeave artifacts = .ok program) :
    link artifacts = .ok program ∧ verify artifacts program = .ok () ∧
    ∃ code, prepare program (artifacts.flatMap Artifact.patches) (fun _ => true) = .ok code := by
  unfold checkedWeave at accepted
  cases linked : link artifacts with
  | error msg => simp [linked, Bind.bind, Except.bind] at accepted
  | ok result =>
    cases verified : verify artifacts result with
    | error msg => simp [linked, verified, Bind.bind, Except.bind] at accepted
    | ok done_ =>
      cases ready : prepare result (artifacts.flatMap Artifact.patches) (fun _ => true) with
      | error msg => simp [linked, verified, ready, Bind.bind, Except.bind] at accepted
      | ok code =>
        simp [linked, verified, ready, Bind.bind, Except.bind, pure, Except.pure] at accepted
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
