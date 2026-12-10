import Faux.Mid.KillModel

/-!
# Soundness of the conservative kill sets

The extra `issued` hypothesis excludes positions which mention a witness that
the allocation clock has not reached yet.  It is exactly the invariant of
positions obtained by projecting existing cells.
-/

namespace Faux.Mid

noncomputable section

set_option maxHeartbeats 1000000

/-! ## Allocation clocks and fresh witnesses -/

structure AllocationClockMono (fuel : Nat) : Prop where
  record : ∀ fields values clock cells next,
    makeRecordCells fuel fields values clock = some (cells, next) → clock ≤ next
  array : ∀ values ty clock cells next,
    makeArrayCells fuel values ty clock = some (cells, next) → clock ≤ next
  map : ∀ values ty clock cells next,
    makeMapCells fuel values ty clock = some (cells, next) → clock ≤ next
  registry : ∀ values ty clock cells next,
    makeRegistryCells fuel values ty clock = some (cells, next) → clock ≤ next
  cell : ∀ value ty clock cell next,
    makeCell?Fuel fuel value ty clock = some (cell, next) → clock ≤ next

theorem allocationClockMono (fuel : Nat) : AllocationClockMono fuel := by
  induction fuel with
  | zero =>
      constructor <;> intros <;> simp_all [makeRecordCells, makeArrayCells,
        makeMapCells, makeRegistryCells, makeCell?Fuel]
  | succ fuel ih =>
      constructor
      · intro fields values clock cells next h
        cases fields with
        | nil => simp [makeRecordCells] at h; omega
        | cons field fields =>
            rw [makeRecordCells] at h
            symm at h
            cases hfind : values.find? (fun entry => decide (entry.1 = field.1)) with
            | none => simp [hfind] at h
            | some value =>
                simp only [hfind] at h
                cases hmake : makeCell?Fuel fuel value.2 field.2 (clock + 1) with
                | none => simp [hmake] at h
                | some made =>
                    simp [hmake] at h
                    cases hrest : makeRecordCells fuel fields values made.2 with
                    | none => simp [hrest] at h
                    | some rest =>
                        simp [hrest] at h
                        rcases h with ⟨rfl, rfl⟩
                        exact Nat.le_trans (Nat.le_trans (Nat.le_succ _)
                          (ih.cell _ _ _ _ _ hmake)) (ih.record _ _ _ _ _ hrest)
      · intro values ty clock cells next h
        cases values with
        | nil => simp [makeArrayCells] at h; omega
        | cons value values =>
            rw [makeArrayCells] at h
            symm at h
            cases hmake : makeCell?Fuel fuel value ty (clock + 1) with
            | none => simp [hmake] at h
            | some made =>
                simp [hmake] at h
                cases hrest : makeArrayCells fuel values ty made.2 with
                | none => simp [hrest] at h
                | some rest =>
                    simp [hrest] at h
                    rcases h with ⟨rfl, rfl⟩
                    exact Nat.le_trans (Nat.le_trans (Nat.le_succ _)
                      (ih.cell _ _ _ _ _ hmake)) (ih.array _ _ _ _ _ hrest)
      · intro values ty clock cells next h
        cases values with
        | nil => simp [makeMapCells] at h; omega
        | cons value values =>
            rw [makeMapCells] at h
            symm at h
            cases hmake : makeCell?Fuel fuel value.2 ty (clock + 1) with
            | none => simp [hmake] at h
            | some made =>
                simp [hmake] at h
                cases hrest : makeMapCells fuel values ty made.2 with
                | none => simp [hrest] at h
                | some rest =>
                    simp [hrest] at h
                    rcases h with ⟨rfl, rfl⟩
                    exact Nat.le_trans (Nat.le_trans (Nat.le_succ _)
                      (ih.cell _ _ _ _ _ hmake)) (ih.map _ _ _ _ _ hrest)
      · intro values ty clock cells next h
        cases values with
        | nil => simp [makeRegistryCells] at h; omega
        | cons value values =>
            rw [makeRegistryCells] at h
            symm at h
            cases hmake : makeCell?Fuel fuel value.2 ty (clock + 1) with
            | none => simp [hmake] at h
            | some made =>
                simp [hmake] at h
                cases hrest : makeRegistryCells fuel values ty made.2 with
                | none => simp [hrest] at h
                | some rest =>
                    simp [hrest] at h
                    rcases h with ⟨rfl, rfl⟩
                    exact Nat.le_trans (Nat.le_trans (Nat.le_succ _)
                      (ih.cell _ _ _ _ _ hmake)) (ih.registry _ _ _ _ _ hrest)
      · intro value ty clock cell next h
        cases value <;> cases ty <;>
          simp only [makeCell?Fuel] at h
        all_goals try contradiction
        case succ.cell.scalar.scalar n =>
            simp [makeCell?Fuel] at h
            rcases h with ⟨rfl, rfl⟩
            omega
        case succ.cell.record.record values fields =>
          generalize hcells : makeRecordCells fuel fields values (clock + 1) = result at h
          cases result with
          | none => simp [hcells] at h
          | some result =>
              rcases result with ⟨cells, final⟩
              simp [hcells] at h
              rcases h with ⟨rfl, rfl⟩
              exact Nat.le_trans (Nat.le_succ _) (ih.record _ _ _ _ _ hcells)
        case succ.cell.sum.sum tag data arms =>
          generalize harm : arms.find? (fun entry => entry.1 = tag) = result at h
          cases result with
          | none => simp [harm] at h
          | some arm =>
              rcases arm with ⟨_, ty⟩
              generalize hmake : makeCell?Fuel fuel data ty (clock + 1) = madeResult at h
              cases madeResult with
              | none => simp [hmake] at h
              | some madeResult =>
                  rcases madeResult with ⟨made, final⟩
                  simp [hmake] at h
                  rcases h with ⟨rfl, rfl⟩
                  exact Nat.le_trans (Nat.le_succ _) (ih.cell _ _ _ _ _ hmake)
        case succ.cell.array.array values item =>
          generalize hcells : makeArrayCells fuel values item (clock + 1) = result at h
          cases result with
          | none => simp [hcells] at h
          | some result =>
              rcases result with ⟨cells, final⟩
              simp [hcells] at h
              rcases h with ⟨rfl, rfl⟩
              exact Nat.le_trans (Nat.le_succ _) (ih.array _ _ _ _ _ hcells)
        case succ.cell.array.fixedArray values item size =>
          split at h
          · contradiction
          · generalize hcells : makeArrayCells fuel values item (clock + 1) = result at h
            cases result with
            | none => simp [hcells] at h
            | some result =>
                rcases result with ⟨cells, final⟩
                simp [hcells] at h
                rcases h with ⟨rfl, rfl⟩
                exact Nat.le_trans (Nat.le_succ _) (ih.array _ _ _ _ _ hcells)
        case succ.cell.map.map values item =>
          generalize hcells : makeMapCells fuel values item (clock + 1) = result at h
          cases result with
          | none => simp [hcells] at h
          | some result =>
              rcases result with ⟨cells, final⟩
              simp [hcells] at h
              rcases h with ⟨rfl, rfl⟩
              exact Nat.le_trans (Nat.le_succ _) (ih.map _ _ _ _ _ hcells)
        case succ.cell.registryMap.registryMap values item =>
          generalize hcells : makeRegistryCells fuel values item (clock + 1) = result at h
          cases result with
          | none => simp [hcells] at h
          | some result =>
              rcases result with ⟨cells, final⟩
              simp [hcells] at h
              rcases h with ⟨rfl, rfl⟩
              exact Nat.le_trans (Nat.le_succ _) (ih.registry _ _ _ _ _ hcells)

theorem makeRecordCells_clock_mono (fuel : Nat) (fields : List (String × Layout))
    (values : List (String × Value)) (clock : Nat) (cells : List (String × Cell))
    (next : Nat) (h : makeRecordCells fuel fields values clock = some (cells, next)) :
    clock ≤ next := (allocationClockMono fuel).record _ _ _ _ _ h

theorem makeArrayCells_clock_mono (fuel : Nat) (values : List Value) (ty : Layout)
    (clock : Nat) (cells : List Cell) (next : Nat)
    (h : makeArrayCells fuel values ty clock = some (cells, next)) : clock ≤ next :=
  (allocationClockMono fuel).array _ _ _ _ _ h

theorem makeMapCells_clock_mono (fuel : Nat) (values : List (Nat × Value)) (ty : Layout)
    (clock : Nat) (cells : List (Nat × Cell)) (next : Nat)
    (h : makeMapCells fuel values ty clock = some (cells, next)) : clock ≤ next :=
  (allocationClockMono fuel).map _ _ _ _ _ h

theorem makeRegistryCells_clock_mono (fuel : Nat) (values : List (String × Value))
    (ty : Layout) (clock : Nat) (cells : List (String × Cell)) (next : Nat)
    (h : makeRegistryCells fuel values ty clock = some (cells, next)) : clock ≤ next :=
  (allocationClockMono fuel).registry _ _ _ _ _ h

theorem makeCell?Fuel_clock_mono (fuel : Nat) (value : Value) (ty : Layout)
    (clock : Nat) (cell : Cell) (next : Nat)
    (h : makeCell?Fuel fuel value ty clock = some (cell, next)) : clock ≤ next :=
  (allocationClockMono fuel).cell _ _ _ _ _ h

theorem makeCell?_clock_mono (value : Value) (ty : Layout) (clock : Nat)
    (cell : Cell) (next : Nat) (h : makeCell? value ty clock = some (cell, next)) :
    clock ≤ next :=
  makeCell?Fuel_clock_mono _ _ _ _ _ _ h

/-! ## Freshly allocated direct witnesses -/

def Body.directFresh (clock : Nat) : Body → Prop
  | .scalar _ => True
  | .record fields => ∀ entry ∈ fields, clock < entry.2.stamp
  | .sum _ data => clock < data.stamp
  | .array items => ∀ cell ∈ items, clock < cell.stamp
  | .map entries => ∀ entry ∈ entries, clock < entry.2.stamp
  | .registryMap entries => ∀ entry ∈ entries, clock < entry.2.stamp

def Cell.directFresh (clock : Nat) (cell : Cell) : Prop :=
  clock < cell.stamp ∧ Body.directFresh clock cell.body

def Cells.directFresh (clock : Nat) (cells : List Cell) : Prop :=
  ∀ cell ∈ cells, Cell.directFresh clock cell

theorem Cell.directFresh_mono {clock later : Nat} {cell : Cell}
    (hclock : clock ≤ later) (h : Cell.directFresh later cell) :
    Cell.directFresh clock cell := by
  rcases h with ⟨hstamp, hbody⟩
  refine ⟨Nat.lt_of_le_of_lt hclock hstamp, ?_⟩
  · cases hbodyCase : cell.body with
    | scalar n => trivial
    | record fields =>
        simp only [hbodyCase, Body.directFresh] at hbody
        intro entry mem
        exact Nat.lt_of_le_of_lt hclock (hbody entry mem)
    | sum tag data =>
        simp only [hbodyCase, Body.directFresh] at hbody
        exact Nat.lt_of_le_of_lt hclock hbody
    | array items =>
        simp only [hbodyCase, Body.directFresh] at hbody
        intro child mem
        exact Nat.lt_of_le_of_lt hclock (hbody child mem)
    | map entries =>
        simp only [hbodyCase, Body.directFresh] at hbody
        intro entry mem
        exact Nat.lt_of_le_of_lt hclock (hbody entry mem)
    | registryMap entries =>
        simp only [hbodyCase, Body.directFresh] at hbody
        intro entry mem
        exact Nat.lt_of_le_of_lt hclock (hbody entry mem)

theorem Cells.directFresh_mono {clock later : Nat} {cells : List Cell}
    (hclock : clock ≤ later) (h : Cells.directFresh later cells) :
    Cells.directFresh clock cells := by
  intro cell mem
  exact Cell.directFresh_mono hclock (h cell mem)

structure AllocationFresh (fuel : Nat) : Prop where
  record : ∀ fields values clock cells next,
    makeRecordCells fuel fields values clock = some (cells, next) →
      ∀ entry ∈ cells, Cell.directFresh clock entry.2
  array : ∀ values ty clock cells next,
    makeArrayCells fuel values ty clock = some (cells, next) →
      Cells.directFresh clock cells
  map : ∀ values ty clock cells next,
    makeMapCells fuel values ty clock = some (cells, next) →
      ∀ entry ∈ cells, Cell.directFresh clock entry.2
  registry : ∀ values ty clock cells next,
    makeRegistryCells fuel values ty clock = some (cells, next) →
      ∀ entry ∈ cells, Cell.directFresh clock entry.2
  cell : ∀ value ty clock cell next,
    makeCell?Fuel fuel value ty clock = some (cell, next) →
      Cell.directFresh clock cell

theorem allocationFresh (fuel : Nat) : AllocationFresh fuel := by
  induction fuel with
  | zero =>
      constructor <;> intros <;> simp_all [makeRecordCells, makeArrayCells,
        makeMapCells, makeRegistryCells, makeCell?Fuel]
  | succ fuel ih =>
      constructor
      · intro fields values clock cells next h
        cases fields with
        | nil =>
            simp [makeRecordCells] at h
            rcases h with ⟨rfl, rfl⟩
            intro entry mem
            simp at mem
        | cons field fields =>
            rw [makeRecordCells] at h
            symm at h
            cases hfind : values.find? (fun entry => decide (entry.1 = field.1)) with
            | none => simp [hfind] at h
            | some value =>
                simp only [hfind] at h
                cases hmake : makeCell?Fuel fuel value.2 field.2 (clock + 1) with
                | none => simp [hmake] at h
                | some made =>
                    simp [hmake] at h
                    cases hrest : makeRecordCells fuel fields values made.2 with
                    | none => simp [hrest] at h
                    | some rest =>
                        simp [hrest] at h
                        rcases h with ⟨rfl, rfl⟩
                        intro entry mem
                        rcases List.mem_cons.mp mem with rfl | mem
                        · exact Cell.directFresh_mono (Nat.le_succ _)
                            (ih.cell _ _ _ _ _ hmake)
                        · exact Cell.directFresh_mono
                            (Nat.le_trans (Nat.le_succ _)
                              (makeCell?Fuel_clock_mono _ _ _ _ _ _ hmake))
                            (ih.record _ _ _ _ _ hrest entry mem)
      · intro values ty clock cells next h
        cases values with
        | nil =>
            simp [makeArrayCells] at h
            rcases h with ⟨rfl, rfl⟩
            intro cell mem
            simp at mem
        | cons value values =>
            rw [makeArrayCells] at h
            symm at h
            cases hmake : makeCell?Fuel fuel value ty (clock + 1) with
            | none => simp [hmake] at h
            | some made =>
                simp [hmake] at h
                cases hrest : makeArrayCells fuel values ty made.2 with
                | none => simp [hrest] at h
                | some rest =>
                    simp [hrest] at h
                    rcases h with ⟨rfl, rfl⟩
                    intro cell mem
                    rcases List.mem_cons.mp mem with rfl | mem
                    · exact Cell.directFresh_mono (Nat.le_succ _)
                        (ih.cell _ _ _ _ _ hmake)
                    · exact Cell.directFresh_mono
                        (Nat.le_trans (Nat.le_succ _)
                          (makeCell?Fuel_clock_mono _ _ _ _ _ _ hmake))
                        (ih.array _ _ _ _ _ hrest cell mem)
      · intro values ty clock cells next h
        cases values with
        | nil =>
            simp [makeMapCells] at h
            rcases h with ⟨rfl, rfl⟩
            intro entry mem
            simp at mem
        | cons value values =>
            rw [makeMapCells] at h
            symm at h
            cases hmake : makeCell?Fuel fuel value.2 ty (clock + 1) with
            | none => simp [hmake] at h
            | some made =>
                simp [hmake] at h
                cases hrest : makeMapCells fuel values ty made.2 with
                | none => simp [hrest] at h
                | some rest =>
                    simp [hrest] at h
                    rcases h with ⟨rfl, rfl⟩
                    intro entry mem
                    rcases List.mem_cons.mp mem with rfl | mem
                    · exact Cell.directFresh_mono (Nat.le_succ _)
                        (ih.cell _ _ _ _ _ hmake)
                    · exact Cell.directFresh_mono
                        (Nat.le_trans (Nat.le_succ _)
                          (makeCell?Fuel_clock_mono _ _ _ _ _ _ hmake))
                        (ih.map _ _ _ _ _ hrest entry mem)
      · intro values ty clock cells next h
        cases values with
        | nil =>
            simp [makeRegistryCells] at h
            rcases h with ⟨rfl, rfl⟩
            intro entry mem
            simp at mem
        | cons value values =>
            rw [makeRegistryCells] at h
            symm at h
            cases hmake : makeCell?Fuel fuel value.2 ty (clock + 1) with
            | none => simp [hmake] at h
            | some made =>
                simp [hmake] at h
                cases hrest : makeRegistryCells fuel values ty made.2 with
                | none => simp [hrest] at h
                | some rest =>
                    simp [hrest] at h
                    rcases h with ⟨rfl, rfl⟩
                    intro entry mem
                    rcases List.mem_cons.mp mem with rfl | mem
                    · exact Cell.directFresh_mono (Nat.le_succ _)
                        (ih.cell _ _ _ _ _ hmake)
                    · exact Cell.directFresh_mono
                        (Nat.le_trans (Nat.le_succ _)
                          (makeCell?Fuel_clock_mono _ _ _ _ _ _ hmake))
                        (ih.registry _ _ _ _ _ hrest entry mem)
      · intro value ty clock cell next h
        cases value <;> cases ty <;>
          simp only [makeCell?Fuel] at h
        all_goals try contradiction
        case succ.cell.scalar.scalar n =>
            rcases h with ⟨rfl, rfl⟩
            exact ⟨Nat.lt_succ_self _, trivial⟩
        case succ.cell.record.record values fields =>
            generalize hcells : makeRecordCells fuel fields values (clock + 1) = result at h
            cases result with
            | none => simp [hcells] at h
            | some result =>
                rcases result with ⟨cells, final⟩
                simp [hcells] at h
                rcases h with ⟨rfl, rfl⟩
                refine ⟨Nat.lt_succ_self _, ?_⟩
                intro entry mem
                exact (Cell.directFresh_mono (Nat.le_succ _)
                  (ih.record _ _ _ _ _ hcells entry mem)).1
        case succ.cell.sum.sum tag data arms =>
            generalize harm : arms.find? (fun entry => entry.1 = tag) = result at h
            cases result with
            | none => simp [harm] at h
            | some arm =>
                rcases arm with ⟨_, ty⟩
                generalize hmake : makeCell?Fuel fuel data ty (clock + 1) = madeResult at h
                cases madeResult with
                | none => simp [hmake] at h
                | some madeResult =>
                    rcases madeResult with ⟨made, final⟩
                    simp [hmake] at h
                    rcases h with ⟨rfl, rfl⟩
                    refine ⟨Nat.lt_succ_self _, ?_⟩
                    exact (Cell.directFresh_mono (Nat.le_succ _)
                      (ih.cell _ _ _ _ _ hmake)).1
        case succ.cell.array.array values item =>
            generalize hcells : makeArrayCells fuel values item (clock + 1) = result at h
            cases result with
            | none => simp [hcells] at h
            | some result =>
                rcases result with ⟨cells, final⟩
                simp [hcells] at h
                rcases h with ⟨rfl, rfl⟩
                refine ⟨Nat.lt_succ_self _, ?_⟩
                intro cell mem
                exact (Cells.directFresh_mono (Nat.le_succ _)
                  (ih.array _ _ _ _ _ hcells) cell mem).1
        case succ.cell.array.fixedArray values item size =>
            split at h
            · contradiction
            · generalize hcells : makeArrayCells fuel values item (clock + 1) = result at h
              cases result with
              | none => simp [hcells] at h
              | some result =>
                  rcases result with ⟨cells, final⟩
                  simp [hcells] at h
                  rcases h with ⟨rfl, rfl⟩
                  refine ⟨Nat.lt_succ_self _, ?_⟩
                  intro cell mem
                  exact (Cells.directFresh_mono (Nat.le_succ _)
                    (ih.array _ _ _ _ _ hcells) cell mem).1
        case succ.cell.map.map values item =>
            generalize hcells : makeMapCells fuel values item (clock + 1) = result at h
            cases result with
            | none => simp [hcells] at h
            | some result =>
                rcases result with ⟨cells, final⟩
                simp [hcells] at h
                rcases h with ⟨rfl, rfl⟩
                refine ⟨Nat.lt_succ_self _, ?_⟩
                intro entry mem
                exact (Cell.directFresh_mono (Nat.le_succ _)
                  (ih.map _ _ _ _ _ hcells entry mem)).1
        case succ.cell.registryMap.registryMap values item =>
            generalize hcells : makeRegistryCells fuel values item (clock + 1) = result at h
            cases result with
            | none => simp [hcells] at h
            | some result =>
                rcases result with ⟨cells, final⟩
                simp [hcells] at h
                rcases h with ⟨rfl, rfl⟩
                refine ⟨Nat.lt_succ_self _, ?_⟩
                intro entry mem
                exact (Cell.directFresh_mono (Nat.le_succ _)
                  (ih.registry _ _ _ _ _ hcells entry mem)).1

theorem makeRecordCells_directFresh (fuel : Nat) (fields : List (String × Layout))
    (values : List (String × Value)) (clock : Nat) (cells : List (String × Cell))
    (next : Nat) (h : makeRecordCells fuel fields values clock = some (cells, next)) :
    Cells.directFresh clock (cells.map Prod.snd) := by
  have hf := (allocationFresh fuel).record _ _ _ _ _ h
  intro cell mem
  rcases List.mem_map.mp mem with ⟨entry, entryMem, rfl⟩
  exact hf entry entryMem

theorem makeArrayCells_directFresh (fuel : Nat) (values : List Value) (ty : Layout)
    (clock : Nat) (cells : List Cell) (next : Nat)
    (h : makeArrayCells fuel values ty clock = some (cells, next)) :
    Cells.directFresh clock cells :=
  (allocationFresh fuel).array _ _ _ _ _ h

theorem makeMapCells_directFresh (fuel : Nat) (values : List (Nat × Value)) (ty : Layout)
    (clock : Nat) (cells : List (Nat × Cell)) (next : Nat)
    (h : makeMapCells fuel values ty clock = some (cells, next)) :
    Cells.directFresh clock (cells.map Prod.snd) := by
  have hf := (allocationFresh fuel).map _ _ _ _ _ h
  intro cell mem
  rcases List.mem_map.mp mem with ⟨entry, entryMem, rfl⟩
  exact hf entry entryMem

theorem makeRegistryCells_directFresh (fuel : Nat) (values : List (String × Value))
    (ty : Layout) (clock : Nat) (cells : List (String × Cell)) (next : Nat)
    (h : makeRegistryCells fuel values ty clock = some (cells, next)) :
    Cells.directFresh clock (cells.map Prod.snd) := by
  have hf := (allocationFresh fuel).registry _ _ _ _ _ h
  intro cell mem
  rcases List.mem_map.mp mem with ⟨entry, entryMem, rfl⟩
  exact hf entry entryMem

theorem makeCell?_directFresh (value : Value) (ty : Layout) (clock : Nat)
    (cell : Cell) (next : Nat) (h : makeCell? value ty clock = some (cell, next)) :
    Cell.directFresh clock cell :=
  (allocationFresh _).cell _ _ _ _ _ h

theorem restampFromGo_clock_mono : ∀ items index clock restamped next,
    restampFromGo items index clock = some (restamped, next) → clock ≤ next := by
  intro items
  induction items with
  | nil => simp [restampFromGo]
  | cons cell rest ih =>
      intro index clock restamped next h
      cases index with
      | zero =>
          simp only [restampFromGo, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
          rcases h with ⟨tail, htail, heq⟩
          rcases tail with ⟨tail, final⟩
          simp only [Option.some.injEq, Prod.mk.injEq] at heq
          rcases heq with ⟨rfl, rfl⟩
          exact Nat.le_trans (Nat.le_succ _) (ih 0 _ _ _ htail)
      | succ index =>
          simp only [restampFromGo, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
          rcases h with ⟨tail, htail, heq⟩
          rcases tail with ⟨tail, final⟩
          simp only [Option.some.injEq, Prod.mk.injEq] at heq
          rcases heq with ⟨rfl, rfl⟩
          exact ih index clock tail final htail

theorem updateAt_clock_mono (w w' : World) (p : Place)
    (f : Cell → Nat → Option (Cell × Nat)) (step : updateAt w p f = some w')
    (hf : ∀ old cell next, f old w.clock = some (cell, next) → w.clock ≤ next) :
    w.clock ≤ w'.clock := by
  simp only [updateAt] at step
  cases hres : resolve w p with
  | none => simp [hres] at step
  | some old =>
      simp only [hres, Option.bind_eq_bind, Option.bind_eq_some_iff] at step
      rcases step with ⟨result, hresult, hreplace⟩
      rcases result with ⟨cell, next⟩
      simp only [Option.bind_eq_some_iff] at hreplace
      rcases hreplace with ⟨w₁, hreplace, heq⟩
      simp only [Option.some.injEq] at heq
      subst w'
      exact hf old cell next hresult

theorem apply_clock_mono (w w' : World) (e : Edit) (step : apply w e = some w') :
    w.clock ≤ w'.clock := by
  cases e with
  | nothing =>
      simp [apply] at step
      subst w'
      exact Nat.le_refl _
  | everything next =>
      simp [apply] at step
      rcases step with ⟨hclock, rfl⟩
      exact hclock
  | store p ty value =>
      simp only [apply] at step
      cases hmake : makeCell? value ty w.clock with
      | none => simp [hmake] at step
      | some alloc =>
          rcases alloc with ⟨newCell, next⟩
          simp [hmake] at step
          refine updateAt_clock_mono w w' p _ step ?_
          intro old cell final hf
          change (if layoutMatches old.body ty = false then none
            else some (old.assign newCell, next)) = some (cell, final) at hf
          split at hf
          · contradiction
          · simp only [Option.some.injEq] at hf
            rcases hf with ⟨rfl, rfl⟩
            exact makeCell?_clock_mono _ _ _ _ _ hmake
  | push p ty value =>
      simp only [apply] at step
      cases hmake : makeCell? value ty w.clock with
      | none => simp [hmake] at step
      | some alloc =>
          rcases alloc with ⟨newCell, next⟩
          simp [hmake] at step
          refine updateAt_clock_mono w w' p _ step ?_
          intro old cell final hf
          change (match old.body with
            | .array items => some ({ old with body := .array (items ++ [newCell]) }, next)
            | _ => none) = some (cell, final) at hf
          cases hbody : old.body with
          | scalar n => simp [hbody] at hf
          | record fields => simp [hbody] at hf
          | sum tag data => simp [hbody] at hf
          | array items =>
              simp only [hbody] at hf
              rcases hf with ⟨rfl, rfl⟩
              exact makeCell?_clock_mono _ _ _ _ _ hmake
          | map entries => simp [hbody] at hf
          | registryMap entries => simp [hbody] at hf
  | pop p oldLength =>
      simp only [apply] at step
      refine updateAt_clock_mono w w' p _ step ?_
      intro old cell next hf
      change (match old.body with
        | .array items =>
            if items.length != oldLength then none
            else some ({ old with body := .array items.dropLast }, w.clock)
        | _ => none) = some (cell, next) at hf
      cases hbody : old.body with
      | scalar n => simp [hbody] at hf
      | record fields => simp [hbody] at hf
      | sum tag data => simp [hbody] at hf
      | array items =>
          simp [hbody] at hf
          omega
      | map entries => simp [hbody] at hf
      | registryMap entries => simp [hbody] at hf
  | insert p index ty value =>
      simp only [apply] at step
      cases hmake : makeCell? value ty w.clock with
      | none => simp [hmake] at step
      | some alloc =>
          rcases alloc with ⟨newCell, clock⟩
          simp [hmake] at step
          refine updateAt_clock_mono w w' p _ step ?_
          intro old cell final hf
          change (match old.body with
            | .array items =>
                if index > items.length then none else
                do let (restamped, next) ← restampFrom (items.insertIdx index newCell) index clock
                   some ({ old with body := .array restamped }, next)
            | _ => none) = some (cell, final) at hf
          cases hbody : old.body with
          | scalar n => simp [hbody] at hf
          | record fields => simp [hbody] at hf
          | sum tag data => simp [hbody] at hf
          | array items =>
              simp [hbody] at hf
              rcases hf with ⟨hbound, hrest⟩
              simp only [Option.bind_eq_some_iff] at hrest
              rcases hrest with ⟨restamped, hrestamp, heq⟩
              simp only [Option.some.injEq] at heq
              rcases heq with ⟨rfl, rfl⟩
              exact Nat.le_trans (makeCell?_clock_mono _ _ w.clock _ _ hmake)
                (restampFromGo_clock_mono _ _ _ _ _ hrestamp)
          | map entries => simp [hbody] at hf
          | registryMap entries => simp [hbody] at hf
  | erase p index =>
      simp only [apply] at step
      refine updateAt_clock_mono w w' p _ step ?_
      intro old cell next hf
      change (match old.body with
        | .array items =>
            if index ≥ items.length then none else
                do let (restamped, next) ← restampFrom (items.eraseIdx index) index w.clock
                   some ({ old with body := .array restamped }, next)
        | _ => none) = some (cell, next) at hf
      cases hbody : old.body with
      | scalar n => simp [hbody] at hf
      | record fields => simp [hbody] at hf
      | sum tag data => simp [hbody] at hf
      | array items =>
          simp [hbody] at hf
          rcases hf with ⟨hbound, hrest⟩
          simp only [Option.bind_eq_some_iff] at hrest
          rcases hrest with ⟨restamped, hrestamp, heq⟩
          simp only [Option.some.injEq] at heq
          rcases heq with ⟨rfl, rfl⟩
          exact restampFromGo_clock_mono _ _ _ _ _ hrestamp
      | map entries => simp [hbody] at hf
      | registryMap entries => simp [hbody] at hf
  | sort p =>
      simp only [apply] at step
      refine updateAt_clock_mono w w' p _ step ?_
      intro old cell next hf
      change (match old.body with
        | .array items =>
            if !sortable items then none else
            do let (sorted, next) ← restampFrom
                 (insertionSort (fun a b =>
                   match scalarValue a, scalarValue b with
                   | some a, some b => decide (a ≤ b)
                    | _, _ => false) items) 0 w.clock
               some ({ old with body := .array sorted }, next)
        | _ => none) = some (cell, next) at hf
      cases hbody : old.body with
      | scalar n => simp [hbody] at hf
      | record fields => simp [hbody] at hf
      | sum tag data => simp [hbody] at hf
      | array items =>
          simp [hbody] at hf
          rcases hf with ⟨hsort, hrest⟩
          simp only [Option.bind_eq_some_iff] at hrest
          rcases hrest with ⟨restamped, hrestamp, heq⟩
          simp only [Option.some.injEq] at heq
          rcases heq with ⟨rfl, rfl⟩
          exact restampFromGo_clock_mono _ _ _ _ _ hrestamp
      | map entries => simp [hbody] at hf
      | registryMap entries => simp [hbody] at hf
  | clear p =>
      simp only [apply] at step
      refine updateAt_clock_mono w w' p _ step ?_
      intro old cell next hf
      change (match old.body with
        | .array _ => some ({ old with body := .array [] }, w.clock)
        | _ => none) = some (cell, next) at hf
      cases hbody : old.body with
      | scalar n => simp [hbody] at hf
      | record fields => simp [hbody] at hf
      | sum tag data => simp [hbody] at hf
      | array items =>
          simp [hbody] at hf
          omega
      | map entries => simp [hbody] at hf
      | registryMap entries => simp [hbody] at hf
  | put p key ty value =>
      simp only [apply] at step
      cases hmake : makeCell? value ty w.clock with
      | none => simp [hmake] at step
      | some alloc =>
          rcases alloc with ⟨newCell, next⟩
          simp [hmake] at step
          refine updateAt_clock_mono w w' p _ step ?_
          intro old cell final hf
          change (match old.body with
            | .map entries =>
                match entries.find? (fun entry => entry.1 = key) with
                | some entry =>
                    if layoutMatches entry.2.body ty = false then none
                    else some ({ old with body := .map (putEntry entries key newCell) }, next)
                | none => some ({ old with body := .map (putEntry entries key newCell) }, next)
            | _ => none) = some (cell, final) at hf
          cases hbody : old.body <;> simp [hbody] at hf
          case map entries =>
            generalize hfind : entries.find? (fun entry => entry.1 = key) = result at hf
            cases result with
            | none =>
                simp [hfind] at hf
                rcases hf with ⟨rfl, rfl⟩
                exact makeCell?_clock_mono _ _ w.clock _ _ hmake
            | some entry =>
                by_cases hmatch : layoutMatches entry.2.body ty = true
                · simp [hfind, hmatch] at hf
                  rcases hf with ⟨rfl, rfl⟩
                  exact makeCell?_clock_mono _ _ w.clock _ _ hmake
                · have hfalse : layoutMatches entry.2.body ty = false := by
                    cases hval : layoutMatches entry.2.body ty <;> simp_all
                  simp [hfind, hfalse] at hf
  | putRegistry p key ty value =>
      simp only [apply] at step
      cases hmake : makeCell? value ty w.clock with
      | none => simp [hmake] at step
      | some alloc =>
          rcases alloc with ⟨newCell, next⟩
          simp [hmake] at step
          refine updateAt_clock_mono w w' p _ step ?_
          intro old cell final hf
          change (match old.body with
            | .registryMap entries =>
                match entries.find? (fun entry => entry.1 = key) with
                | some entry =>
                    if layoutMatches entry.2.body ty = false then none
                    else some ({ old with body := .registryMap (putRegistryEntry entries key newCell) }, next)
                | none => some ({ old with body := .registryMap (putRegistryEntry entries key newCell) }, next)
            | _ => none) = some (cell, final) at hf
          cases hbody : old.body <;> simp [hbody] at hf
          case registryMap entries =>
            generalize hfind : entries.find? (fun entry => entry.1 = key) = result at hf
            cases result with
            | none =>
                simp [hfind] at hf
                rcases hf with ⟨rfl, rfl⟩
                exact makeCell?_clock_mono _ _ w.clock _ _ hmake
            | some entry =>
                by_cases hmatch : layoutMatches entry.2.body ty = true
                · simp [hfind, hmatch] at hf
                  rcases hf with ⟨rfl, rfl⟩
                  exact makeCell?_clock_mono _ _ w.clock _ _ hmake
                · have hfalse : layoutMatches entry.2.body ty = false := by
                    cases hval : layoutMatches entry.2.body ty <;> simp_all
                  simp [hfind, hfalse] at hf
  | remove p key =>
      simp only [apply] at step
      refine updateAt_clock_mono w w' p _ step ?_
      intro old cell next hf
      change (match old.body with
        | .map entries => some ({ old with body := .map (mapRemove entries key) }, w.clock)
        | _ => none) = some (cell, next) at hf
      cases hbody : old.body <;> simp [hbody] at hf
      rcases hf with ⟨rfl, rfl⟩
      exact Nat.le_refl _
  | removeRegistry p key =>
      simp only [apply] at step
      refine updateAt_clock_mono w w' p _ step ?_
      intro old cell next hf
      change (match old.body with
        | .registryMap entries =>
            some ({ old with body := .registryMap (registryRemove entries key) }, w.clock)
        | _ => none) = some (cell, next) at hf
      cases hbody : old.body <;> simp [hbody] at hf
      rcases hf with ⟨rfl, rfl⟩
      exact Nat.le_refl _
  | takeLocal activation p =>
      simp only [apply] at step
      cases hroot : p.root with
      | resource name => simp [hroot] at step
      | component entity name stamp => simp [hroot] at step
      | «local» owner stamp =>
          by_cases hactivation : owner = activation
          · by_cases hpath : p.path = []
            · simp [hroot, hactivation, hpath] at step
              rcases step with ⟨hmem, hw⟩
              subst w'
              exact Nat.le_refl _
            · simp [hroot, hactivation, hpath] at step
          · simp [hroot, hactivation] at step
  | attach entity name ty value =>
      simp only [apply] at step
      by_cases henemy : w.entities.contains entity = true
      · simp only [henemy, Bool.not_true, Bool.false_eq_true, ↓reduceIte] at step
        cases hmake : makeCell? value ty w.clock with
        | none => simp [hmake] at step
        | some alloc =>
            rcases alloc with ⟨newCell, next⟩
            simp [hmake] at step
            subst w'
            exact makeCell?_clock_mono _ _ _ _ _ hmake
      · have hmem : ¬ Membership.mem w.entities entity := by simpa using henemy
        simp [hmem] at step
  | detach entity name =>
      simp only [apply] at step
      by_cases henemy : w.entities.contains entity = true
      · simp only [henemy, Bool.not_true, Bool.false_eq_true, ↓reduceIte] at step
        cases hroot : componentRoot w entity name with
        | none => simp [hroot] at step
        | some root =>
            simp [hroot] at step
            subst w'
            exact Nat.le_refl _
      · have hmem : ¬ Membership.mem w.entities entity := by simpa using henemy
        simp [hmem] at step
  | destroy entity =>
      simp only [apply, Option.some.injEq] at step
      subst w'
      exact Nat.le_refl _
  | spawn =>
      simp only [apply, Option.some.injEq] at step
      subst w'
      exact Nat.le_refl _

theorem issued_apply (w w' : World) (e : Edit) (f : Fact)
    (step : apply w e = some w') (fresh : issued w f) : issued w' f := by
  have clock := apply_clock_mono w w' e step
  cases f with
  | «at» kind p =>
      refine ⟨?_, ?_⟩
      · rcases fresh with ⟨hroot, hpath⟩
        cases hrootCase : p.root with
        | resource name => simp [rootIssued, hrootCase]
        | component entity name stamp =>
            simp [rootIssued, hrootCase] at hroot ⊢
            exact Nat.le_trans hroot clock
        | «local» owner stamp =>
            simp [rootIssued, hrootCase] at hroot ⊢
            exact Nat.le_trans hroot clock
      · intro entry mem
        exact Nat.le_trans (fresh.2 entry mem) clock
  | installed entity name => trivial
  | alive entity => trivial
  | notAlive entity => trivial

/-! ## Resolution and allocation freshness -/

theorem Body.child_stamp_lt {clock : Nat} {body : Body} {step : Step} {child : Cell}
    (hf : Body.directFresh clock body) (hchild : body.child step = some child) :
    clock < child.stamp := by
  cases body <;> cases step <;>
    simp only [Body.child] at hchild
  all_goals simp only [Body.directFresh] at hf
  all_goals try contradiction
  all_goals
    first
    | (split at hchild
       case h_1 =>
         rename_i entry hfind
         simp only [Option.some.injEq] at hchild
         subst child
         exact hf _ (List.mem_of_find?_eq_some hfind)
       case h_2 => simp at hchild)
    | exact hf _ (List.mem_of_getElem? hchild)
    | split at hchild <;> simp_all

theorem resolveFrom_directFresh_none {clock : Nat} {cell : Cell}
    {path : List (Step × Nat)}
    (hf : Cell.directFresh clock cell) (hissued : ∀ entry ∈ path, entry.2 ≤ clock)
    (hpath : path ≠ []) : resolveFrom cell path = none := by
  cases path with
  | nil => contradiction
  | cons entry rest =>
      rcases entry with ⟨step, stamp⟩
      cases hchild : cell.child step with
      | none => simp [resolveFrom, hchild]
      | some child =>
          have hlt := Body.child_stamp_lt hf.2 hchild
          have hle : stamp ≤ clock := hissued (step, stamp) (by simp)
          by_cases hstamp : child.stamp = stamp
          · exfalso
            omega
          · simp [resolveFrom, hchild]
            intro heq
            exact (hstamp heq).elim

theorem updateDirect_child (cell : Cell) (step : Step) (new old : Cell)
    (hchild : cell.child step = some old) :
    (updateDirect cell step new).child step = some new := by
  cases cell with
  | mk stamp body =>
      cases body <;> cases step <;>
        simp only [updateDirect, Cell.child, Body.child] at hchild ⊢
      all_goals try contradiction
      case mk.record.field fields name =>
        split at hchild
        case h_1 =>
          rename_i entry hfind
          have hp :
              ((fun entry : String × Cell => decide (entry.1 = name)) ∘
                fun entry => if entry.1 = name then (name, new) else entry) =
                (fun entry : String × Cell => decide (entry.1 = name)) := by
            funext entry
            by_cases h : entry.1 = name <;> simp [h]
          have hname : entry.1 = name := by simpa using List.find?_some hfind
          simp [hp, hfind, hname]
        case h_2 => simp at hchild
      case mk.map.key entries key =>
        split at hchild
        case h_1 =>
          rename_i entry hfind
          have hp :
              ((fun entry : Nat × Cell => decide (entry.1 = key)) ∘
                fun entry => if entry.1 = key then (key, new) else entry) =
                (fun entry : Nat × Cell => decide (entry.1 = key)) := by
            funext entry
            by_cases h : entry.1 = key <;> simp [h]
          have hkey : entry.1 = key := by simpa using List.find?_some hfind
          simp [hp, hfind, hkey]
        case h_2 => simp at hchild
      case mk.registryMap.registryKey entries key =>
        split at hchild
        case h_1 =>
          rename_i entry hfind
          have hp :
              ((fun entry : String × Cell => decide (entry.1 = key)) ∘
                fun entry => if entry.1 = key then (key, new) else entry) =
                (fun entry : String × Cell => decide (entry.1 = key)) := by
            funext entry
            by_cases h : entry.1 = key <;> simp [h]
          have hkey : entry.1 = key := by simpa using List.find?_some hfind
          simp [hp, hfind, hkey]
        case h_2 => simp at hchild
      all_goals simp_all [List.getElem?_modify]

/- Superseded by the direct resolution lemma below.
theorem updateDirect_other (cell : Cell) (step other : Step) (new old : Cell)
    (hne : step ≠ other) (hchild : cell.child other = some old) :
    (updateDirect cell step new).child other = some old := by
  cases cell with
  | mk stamp body =>
      cases body <;> cases step <;> cases other <;>
        simp only [updateDirect, Cell.child, Body.child] at hchild ⊢
      all_goals try contradiction
      all_goals try simp_all
      all_goals try exact (hne rfl).elim
      case mk.sum.case.case tag data stepTag otherTag =>
        have hne' : otherTag ≠ stepTag := Ne.symm hne
        simp [hchild.1, hne']
      case mk.record.field fields name otherName =>
        split at hchild
        case h_1 =>
          rename_i entry hfind
          have hp :
              ((fun entry : String × Cell => decide (entry.1 = otherName)) ∘
                fun entry => if entry.1 = name then (name, new) else entry) =
                (fun entry : String × Cell => decide (entry.1 = otherName)) := by
            funext entry
            by_cases h : entry.1 = name <;> simp [h, hne]
          have hother : entry.1 = otherName := by simpa using List.find?_some hfind
          have hne' : otherName ≠ name := Ne.symm hne
          have hold : entry.2 = old := by simpa using hchild
          simp [hp, hfind, hother, hne', hold]
        case h_2 => simp at hchild

theorem updateDirect_other_inv (cell : Cell) (step other : Step) (new result : Cell)
    (hne : step ≠ other)
    (hchild : (updateDirect cell step new).child other = some result) :
    cell.child other = some result := by
  cases cell with
  | mk stamp body =>
      cases body <;> cases step <;> cases other <;>
        simp only [updateDirect, Cell.child, Body.child] at hchild ⊢
      all_goals try contradiction
      all_goals try simp_all
      case mk.sum.case.case tag data stepTag otherTag =>
        have hne' : otherTag ≠ stepTag := Ne.symm hne
        split at hchild <;> simp_all
      case mk.record.field fields name otherName =>
        split at hchild
        case h_1 =>
          rename_i entry hfind
          have hp :
              ((fun entry : String × Cell => decide (entry.1 = otherName)) ∘
                fun entry => if entry.1 = name then (name, new) else entry) =
                (fun entry : String × Cell => decide (entry.1 = otherName)) := by
            funext entry
            by_cases h : entry.1 = name <;> simp [h, hne]
          have hne' : otherName ≠ name := Ne.symm hne
          cases hraw : List.find? (fun entry : String × Cell => decide (entry.1 = otherName)) fields with
          | none => simp [hraw] at hfind
          | some original =>
              have hother : original.1 = otherName := by
                simpa using List.find?_some hraw
              have heq : original = entry := by
                simpa [hraw, hother, hne'] using hfind
              subst entry
              simp [hraw]
        case h_2 => simp at hchild
      case mk.map.key entries key otherKey =>
        split at hchild
        case h_1 =>
          rename_i entry hfind
          have hp :
              ((fun entry : Nat × Cell => decide (entry.1 = otherKey)) ∘
                fun entry => if entry.1 = key then (key, new) else entry) =
                (fun entry : Nat × Cell => decide (entry.1 = otherKey)) := by
            funext entry
            by_cases h : entry.1 = key <;> simp [h, hne]
          have hne' : otherKey ≠ key := Ne.symm hne
          cases hraw : List.find? (fun entry : Nat × Cell => decide (entry.1 = otherKey)) entries with
          | none => simp [hraw] at hfind
          | some original =>
              have hother : original.1 = otherKey := by
                simpa using List.find?_some hraw
              have heq : original = entry := by
                simpa [hraw, hother, hne'] using hfind
              subst entry
              simp [hraw]
        case h_2 => simp at hchild
      case mk.registryMap.registryKey entries key otherKey =>
        split at hchild
        case h_1 =>
          rename_i entry hfind
          have hp :
              ((fun entry : String × Cell => decide (entry.1 = otherKey)) ∘
                fun entry => if entry.1 = key then (key, new) else entry) =
                (fun entry : String × Cell => decide (entry.1 = otherKey)) := by
            funext entry
            by_cases h : entry.1 = key <;> simp [h, hne]
          have hne' : otherKey ≠ key := Ne.symm hne
          cases hraw : List.find? (fun entry : String × Cell => decide (entry.1 = otherKey)) entries with
          | none => simp [hraw] at hfind
          | some original =>
              have hother : original.1 = otherKey := by
                simpa using List.find?_some hraw
              have heq : original = entry := by
                simpa [hraw, hother, hne'] using hfind
              subst entry
              simp [hraw]
        case h_2 => simp at hchild
      case mk.map.key entries key otherKey =>
        split at hchild
        case h_1 =>
          rename_i entry hfind
          have hp :
              ((fun entry : Nat × Cell => decide (entry.1 = otherKey)) ∘
                fun entry => if entry.1 = key then (key, new) else entry) =
                (fun entry : Nat × Cell => decide (entry.1 = otherKey)) := by
            funext entry
            by_cases h : entry.1 = key <;> simp [h, hne]
          have hother : entry.1 = otherKey := by simpa using List.find?_some hfind
          have hne' : otherKey ≠ key := Ne.symm hne
          have hold : entry.2 = old := by simpa using hchild
          simp [hp, hfind, hother, hne', hold]
        case h_2 => simp at hchild
      case mk.registryMap.registryKey entries key otherKey =>
        split at hchild
        case h_1 =>
          rename_i entry hfind
          have hp :
              ((fun entry : String × Cell => decide (entry.1 = otherKey)) ∘
                fun entry => if entry.1 = key then (key, new) else entry) =
                (fun entry : String × Cell => decide (entry.1 = otherKey)) := by
            funext entry
            by_cases h : entry.1 = key <;> simp [h, hne]
          have hother : entry.1 = otherKey := by simpa using List.find?_some hfind
          have hne' : otherKey ≠ key := Ne.symm hne
          have hold : entry.2 = old := by simpa using hchild
          simp [hp, hfind, hother, hne', hold]
        case h_2 => simp at hchild

-/

theorem resolveFrom_updateDirect_other (cell : Cell) (step other : Step) (new : Cell)
    (stamp : Nat) (rest : List (Step × Nat)) (hne : step ≠ other) :
    resolveFrom (updateDirect cell step new) ((other, stamp) :: rest) =
      resolveFrom cell ((other, stamp) :: rest) := by
  cases cell with
  | mk rootStamp body =>
      cases body <;> cases step <;> cases other <;>
        simp only [resolveFrom, updateDirect, Cell.child, Body.child]
      all_goals try rfl
      all_goals try contradiction
      all_goals try simp
      case mk.sum.case.case tag data stepTag otherTag =>
        have hne' : stepTag ≠ otherTag := by
          intro h
          apply hne
          simp [h]
        have hne'' : otherTag ≠ stepTag := Ne.symm hne'
        by_cases htag : tag = stepTag <;> by_cases hother : tag = otherTag <;>
          simp [htag, hother, hne', hne'']
      case mk.record.field fields name otherName =>
        have hne' : name ≠ otherName := by
          intro h
          apply hne
          simp [h]
        have hp :
            ((fun entry : String × Cell => decide (entry.1 = otherName)) ∘
              fun entry => if entry.1 = name then (name, new) else entry) =
              (fun entry : String × Cell => decide (entry.1 = otherName)) := by
          funext entry
          by_cases h : entry.1 = name <;> simp [h, hne']
        cases hfind : List.find? (fun entry : String × Cell => decide (entry.1 = otherName)) fields with
        | none => simp [hp, hfind]
        | some entry =>
            have he : entry.1 = otherName := by simpa using List.find?_some hfind
            have hne'' : otherName ≠ name := Ne.symm hne'
            simp [hp, hfind, he, hne'']
      case mk.map.key entries key otherKey =>
        have hne' : key ≠ otherKey := by
          intro h
          apply hne
          simp [h]
        have hp :
            ((fun entry : Nat × Cell => decide (entry.1 = otherKey)) ∘
              fun entry => if entry.1 = key then (key, new) else entry) =
              (fun entry : Nat × Cell => decide (entry.1 = otherKey)) := by
          funext entry
          by_cases h : entry.1 = key <;> simp [h, hne']
        cases hfind : List.find? (fun entry : Nat × Cell => decide (entry.1 = otherKey)) entries with
        | none => simp [hp, hfind]
        | some entry =>
            have he : entry.1 = otherKey := by simpa using List.find?_some hfind
            have hne'' : otherKey ≠ key := Ne.symm hne'
            simp [hp, hfind, he, hne'']
      case mk.registryMap.registryKey entries key otherKey =>
        have hne' : key ≠ otherKey := by
          intro h
          apply hne
          simp [h]
        have hp :
            ((fun entry : String × Cell => decide (entry.1 = otherKey)) ∘
              fun entry => if entry.1 = key then (key, new) else entry) =
              (fun entry : String × Cell => decide (entry.1 = otherKey)) := by
          funext entry
          by_cases h : entry.1 = key <;> simp [h, hne']
        cases hfind : List.find? (fun entry : String × Cell => decide (entry.1 = otherKey)) entries with
        | none => simp [hp, hfind]
        | some entry =>
            have he : entry.1 = otherKey := by simpa using List.find?_some hfind
            have hne'' : otherKey ≠ key := Ne.symm hne'
            simp [hp, hfind, he, hne'']
      case mk.array.index.index items index otherIndex =>
        have hne' : index ≠ otherIndex := by
          intro h
          apply hne
          simp [h]
        simp [List.getElem?_modify, hne']
      case mk.sum.case.field tag data stepTag other =>
        by_cases htag : tag = stepTag <;> simp [htag]
      case mk.sum.case.index tag data stepTag other =>
        by_cases htag : tag = stepTag <;> simp [htag]
      case mk.sum.case.key tag data stepTag other =>
        by_cases htag : tag = stepTag <;> simp [htag]
      case mk.sum.case.registryKey tag data stepTag other =>
        by_cases htag : tag = stepTag <;> simp [htag]

def Observation (kind : PlaceFact) (cell : Cell) : Prop :=
  match kind with
  | .valid => True
  | .len n => bodyLength cell.body = some n
  | .tag name => match cell.body with | .sum tag _ => tag = name | _ => False
  | .val value => Cell.view cell = value

def ObsEq (kind : PlaceFact) (old new : Cell) : Prop :=
  Observation kind old ↔ Observation kind new

theorem updatePath_root_shape (cell : Cell) (path : List (Step × Nat)) (newCell : Cell)
    (kind : PlaceFact) (hpath : path ≠ []) (hval : ∀ value, kind ≠ .val value) :
    Observation kind (updatePath cell path newCell) ↔ Observation kind cell := by
  cases kind with
  | valid => trivial
  | len n =>
      cases path with
      | nil => contradiction
      | cons entry rest =>
          rcases entry with ⟨step, stamp⟩
          cases hchild : cell.child step with
          | none =>
              have hbody : cell.body.child step = none := hchild
              simp [updatePath, hbody, Observation, bodyLength]
          | some child =>
              have hbody : cell.body.child step = some child := hchild
              simp only [updatePath, hbody]
              cases cell with
              | mk rootStamp body =>
                  cases body <;> cases step <;> simp only [Body.child] at hbody
                  all_goals simp_all [updateDirect, Observation, bodyLength]
  | tag name =>
      cases path with
      | nil => contradiction
      | cons entry rest =>
          rcases entry with ⟨step, stamp⟩
          cases hchild : cell.child step with
          | none =>
              have hbody : cell.body.child step = none := hchild
              simp [updatePath, hbody, Observation]
          | some child =>
              have hbody : cell.body.child step = some child := hchild
              simp only [updatePath, hbody]
              cases cell with
              | mk rootStamp body =>
                  cases body <;> cases step <;> simp only [Body.child] at hbody
                  all_goals simp_all [updateDirect, Observation]
  | val value => exact (hval value rfl).elim

theorem resolveFrom_cons_some {cell : Cell} {step : Step} {stamp : Nat}
    {rest : List (Step × Nat)} {result : Cell}
    (h : resolveFrom cell ((step, stamp) :: rest) = some result) :
    ∃ child, cell.child step = some child ∧ child.stamp = stamp ∧
      resolveFrom child rest = some result := by
  simp only [resolveFrom] at h
  generalize hchild : cell.child step = resultChild at h
  cases resultChild with
  | none => simp [hchild] at h
  | some child =>
      by_cases hstamp : child.stamp = stamp
      · have hne : (child.stamp != stamp) = false := by simp [hstamp]
        simp [hchild, hne] at h
        exact ⟨child, by simpa using hchild, hstamp, h.2⟩
      · simp [hchild] at h
        exact (hstamp h.1).elim

def PathPrefix (a b : List (Step × Nat)) : Prop := ∃ rest, b = a ++ rest

theorem updatePath_stamp (cell : Cell) (path : List (Step × Nat))
    (newCell oldCell : Cell) (hres : resolveFrom cell path = some oldCell)
    (hnew : newCell.stamp = oldCell.stamp) :
    (updatePath cell path newCell).stamp = cell.stamp := by
  induction path generalizing cell oldCell with
  | nil =>
      simp only [resolveFrom, Option.some.injEq] at hres
      subst oldCell
      simpa [updatePath] using hnew
  | cons entry path ih =>
      rcases entry with ⟨step, stamp⟩
      simp only [resolveFrom] at hres
      generalize hchild : cell.child step = result at hres
      cases result with
      | none => simp [hchild] at hres
      | some child =>
          by_cases hstamp : child.stamp = stamp
          · have hbody : cell.body.child step = some child := hchild
            simp only [updatePath, hbody]
            change (updateDirect cell step (updatePath child path newCell)).stamp = cell.stamp
            rfl
          · simp [hchild] at hres
            exact (hstamp hres.1).elim

theorem updatePath_resolve_outside (cell : Cell) (path : List (Step × Nat))
    (newCell oldCell : Cell) (hres : resolveFrom cell path = some oldCell)
    (hnew : newCell.stamp = oldCell.stamp) (kind : PlaceFact)
    (r : List (Step × Nat)) (hnot : ¬ PathPrefix path r)
    (hval : (∃ value, kind = .val value) → ¬ PathPrefix r path)
    {result : Cell} (hafter : resolveFrom (updatePath cell path newCell) r = some result) :
    ∃ old, resolveFrom cell r = some old ∧ ObsEq kind old result := by
  induction path generalizing cell oldCell r result with
  | nil => exact (hnot ⟨r, by simp⟩).elim
  | cons entry path ih =>
      rcases entry with ⟨step, stamp⟩
      cases r with
      | nil =>
          have hvalAll : ∀ value, kind ≠ .val value := by
            intro value hv
            exact (hval ⟨value, hv⟩) ⟨_, rfl⟩
          have hresult : result = updatePath cell ((step, stamp) :: path) newCell := by
            simpa [resolveFrom] using hafter.symm
          subst result
          refine ⟨cell, by simp [resolveFrom], ?_⟩
          exact (updatePath_root_shape cell ((step, stamp) :: path) newCell kind
            (by simp) hvalAll).symm
      | cons otherEntry rest =>
          rcases otherEntry with ⟨other, otherStamp⟩
          by_cases hstep : step = other
          · subst other
            have hresTail : resolveFrom cell ((step, stamp) :: path) = some oldCell := hres
            rcases resolveFrom_cons_some hresTail with ⟨child, hchild, hstamp, hchildRes⟩
            have hbody : cell.body.child step = some child := hchild
            have hupdated := updateDirect_child cell step
              (updatePath child path newCell) child hchild
            have hstampUpdated : (updatePath child path newCell).stamp = child.stamp :=
              updatePath_stamp child path newCell oldCell hchildRes hnew
            rcases resolveFrom_cons_some hafter with
              ⟨updatedChild, hafterChild, hafterStamp, hafterRest⟩
            have hchildEq : updatedChild = updatePath child path newCell := by
              simpa [updatePath, hbody, resolveFrom, hupdated] using hafterChild.symm
            subst updatedChild
            have hstampEq : otherStamp = child.stamp := by
              simpa [hstampUpdated] using hafterStamp.symm
            have hnotTail : ¬ PathPrefix path rest := by
              rintro ⟨suffix, rfl⟩
              exact hnot ⟨suffix, by simp [hstampEq, hstamp]⟩
            have hvalTail : (∃ value, kind = .val value) → ¬ PathPrefix rest path := by
              intro hv
              rintro ⟨suffix, rfl⟩
              exact hval hv ⟨suffix, by simp [hstampEq, hstamp]⟩
            rcases ih child oldCell hchildRes hnew rest hnotTail hvalTail hafterRest with
              ⟨old, hold, hobs⟩
            exact ⟨old, by
              have hresEq : resolveFrom cell ((step, child.stamp) :: rest) =
                  resolveFrom child rest := by
                rw [resolveFrom, hchild]
                simp
              rw [hstampEq, hresEq]
              exact hold, hobs⟩
          · have hresTail : resolveFrom cell ((step, stamp) :: path) = some oldCell := hres
            rcases resolveFrom_cons_some hresTail with ⟨child, hchild, _, _⟩
            have hbody : cell.body.child step = some child := hchild
            have heq := resolveFrom_updateDirect_other cell step other
              (updatePath child path newCell) otherStamp rest hstep
            refine ⟨result, ?_, by rfl⟩
            simpa [updatePath, hbody, heq] using hafter

theorem updatePath_resolve_prefix (cell : Cell) (path suffix : List (Step × Nat))
    (newCell oldCell : Cell) (hres : resolveFrom cell path = some oldCell)
    (hnew : newCell.stamp = oldCell.stamp) :
    resolveFrom (updatePath cell path newCell) (path ++ suffix) =
      resolveFrom newCell suffix := by
  induction path generalizing cell oldCell with
  | nil =>
      simp only [List.nil_append] at hres ⊢
      cases hres
      rfl
  | cons entry path ih =>
      rcases entry with ⟨step, stamp⟩
      simp only [List.cons_append, resolveFrom] at hres
      generalize hchild : cell.child step = result at hres
      cases result with
      | none => simp [hchild] at hres
      | some child =>
          by_cases hstamp : child.stamp = stamp
          · have hne : (child.stamp != stamp) = false := by simp [hstamp]
            simp [hchild, hne] at hres
            have hbody : cell.body.child step = some child := hchild
            have hupdated := updateDirect_child cell step
              (updatePath child path newCell) child hchild
            have hstampUpdated : (updatePath child path newCell).stamp = child.stamp :=
              updatePath_stamp child path newCell oldCell hres.2 hnew
            simpa [updatePath, hbody, resolveFrom, hupdated, hstampUpdated, hstamp] using
              ih child oldCell hres.2 hnew
          · simp [hchild] at hres
            exact (hstamp hres.1).elim

/-! ## Update facts and simple edits -/

theorem updateAt_some (w w' : World) (p : Place) (f : Cell → Nat → Option (Cell × Nat))
    (step : updateAt w p f = some w') :
    ∃ old new next rootWorld, resolve w p = some old ∧
      f old w.clock = some (new, next) ∧
      ∃ root, rootCell w p.root = some root ∧ resolveFrom root p.path = some old ∧
      replaceRoot w p.root (updatePath root p.path new) = some rootWorld ∧
      w' = { rootWorld with clock := next } := by
  cases hres : resolve w p with
  | none => simp [updateAt, hres] at step
  | some old =>
      cases hf : f old w.clock with
      | none => simp [updateAt, hres, hf] at step
      | some made =>
          rcases made with ⟨new, next⟩
          simp only [updateAt, hres, hf, Option.bind_eq_bind, Option.bind_eq_some_iff] at step
          rcases step with ⟨result, hresult, hreplace⟩
          cases hresult
          simp only [Option.bind_eq_some_iff] at hreplace
          rcases hreplace with ⟨rootWorld, hreplace, heq⟩
          cases hc : rootCell w p.root with
          | none => simp [resolve, hc] at hres
          | some root =>
              have htail : resolveFrom root p.path = some old := by
                simpa only [resolve, hc, Option.bind] using hres
              simp only [Option.some.injEq] at heq
              subst w'
              have hr : replaceRoot w p.root (updatePath root p.path new) = some rootWorld := by
                simpa only [hc, Option.getD_some] using hreplace
              exact ⟨old, new, next, rootWorld, rfl, hf, root, rfl, htail, hr, rfl⟩

theorem rootCellEntries_map_same : ∀ (entries : List (Root × Cell)) (root : Root) (new : Cell),
    entries.any (fun entry => decide (entry.1 = root)) = true →
    rootCellEntries (entries.map fun entry => if entry.1 = root then (root, new) else entry) root =
      some new
  | [], _, _, hany => by simp [rootCellEntries] at hany
  | (r, cell) :: entries, root, new, hany => by
      by_cases he : r = root
      · simp [rootCellEntries, he]
      · simp only [rootCellEntries, List.map_cons, he, ↓reduceIte]
        apply rootCellEntries_map_same
        simpa [List.any_cons, he] using hany

theorem rootCell_replaceRoot_same (w : World) (root : Root) (new : Cell)
    (rootWorld : World) (hr : replaceRoot w root new = some rootWorld) :
    rootCell rootWorld root = some new := by
  unfold replaceRoot at hr
  split at hr
  · rename_i hany
    simp only [Option.some.injEq] at hr
    subst rootWorld
    exact rootCellEntries_map_same w.roots root new hany
  · simp at hr

theorem resolve_replaceRoot_same (w : World) (p : Place) (new old : Cell)
    (hres : resolve w p = some old) (hstamp : new.stamp = old.stamp)
    (root : Cell) (hc : rootCell w p.root = some root)
    (hr : replaceRoot w p.root (updatePath root p.path new) = some rootWorld)
    (clock : Nat)
    (suffix : List (Step × Nat)) :
    resolve { rootWorld with clock := clock }
      { p with path := p.path ++ suffix } = resolveFrom new suffix := by
  unfold resolve
  change (rootCell rootWorld p.root).bind (fun cell => resolveFrom cell (p.path ++ suffix)) = _
  rw [rootCell_replaceRoot_same w p.root (updatePath root p.path new) _ hr]
  have htail : resolveFrom root p.path = some old := by
    simpa only [resolve, hc, Option.bind] using hres
  change resolveFrom (updatePath root p.path new) (p.path ++ suffix) = resolveFrom new suffix
  exact updatePath_resolve_prefix root p.path suffix new old htail hstamp

theorem rootCellEntries_map_other : ∀ (entries : List (Root × Cell)) (edited other : Root)
    (new : Cell) (hne : edited ≠ other),
    rootCellEntries (entries.map fun entry => if entry.1 = edited then (edited, new) else entry)
      other = rootCellEntries entries other
  | [], _, _, _, _ => rfl
  | (r, cell) :: entries, edited, other, new, hne => by
      by_cases he : r = edited
      · have ho : r ≠ other := by intro h; exact hne (he.symm.trans h)
        simp [rootCellEntries, he, hne, rootCellEntries_map_other entries edited other new hne]
      · simp [rootCellEntries, he, rootCellEntries_map_other entries edited other new hne]

theorem resolve_replaceRoot_other (w rootWorld : World) (edited other : Root) (new : Cell)
    (hr : replaceRoot w edited new = some rootWorld) (hne : edited ≠ other)
    (path : List (Step × Nat)) :
    resolve rootWorld { root := other, path := path } =
      resolve w { root := other, path := path } := by
  unfold replaceRoot at hr
  split at hr
  · rename_i hany
    simp only [Option.some.injEq] at hr
    subst rootWorld
    simp only [resolve, rootCell]
    rw [rootCellEntries_map_other w.roots edited other new hne]
  · simp at hr

def Preserves (w w' : World) (kind : PlaceFact) (q : Place) : Prop :=
  ∀ result, resolve w' q = some result →
    ∃ old, resolve w q = some old ∧ (Observation kind old → Observation kind result)

theorem holds_at_of_preserves {w w' : World} {kind : PlaceFact} {q : Place}
    (h : holds w (.at kind q)) (hp : Preserves w w' kind q)
    (hex : kind = .valid → ∃ result, resolve w' q = some result) : holds w' (.at kind q) := by
  cases kind with
  | valid =>
      rcases hex rfl with ⟨result, hresult⟩
      exact ⟨result, hresult⟩
  | len n =>
      intro result hresult
      rcases hp result hresult with ⟨old, hold, hobs⟩
      exact hobs (h old hold)
  | tag name =>
      intro result hresult
      rcases hp result hresult with ⟨old, hold, hobs⟩
      exact hobs (h old hold)
  | val value =>
      intro result hresult
      rcases hp result hresult with ⟨old, hold, hobs⟩
      exact hobs (h old hold)

theorem updateAt_world_eq (w w' : World) (p : Place)
    (f : Cell → Nat → Option (Cell × Nat)) (old new : Cell) (next : Nat)
    (rootWorld : World) (hres : resolve w p = some old)
    (hf : f old w.clock = some (new, next))
    (hr : replaceRoot w p.root (updatePath ((rootCell w p.root).getD old) p.path new) =
      some rootWorld) (step : updateAt w p f = some w') :
    w' = { rootWorld with clock := next } := by
  simp only [updateAt, hres, hf, Option.bind_eq_bind, Option.bind_eq_some_iff] at step
  rcases step with ⟨result, hresult, hreplace⟩
  cases hresult
  simp only [Option.bind_eq_some_iff] at hreplace
  rcases hreplace with ⟨rw, hreplace, heq⟩
  simp only [Option.some.injEq] at heq
  have hrw : rw = rootWorld := Option.some.inj (hreplace.symm.trans hr)
  subst rw
  exact heq.symm

theorem resolveFrom_append (cell : Cell) (path suffix : List (Step × Nat)) (old : Cell)
    (hres : resolveFrom cell path = some old) :
    resolveFrom cell (path ++ suffix) = resolveFrom old suffix := by
  induction path generalizing cell old with
  | nil =>
      simp only [resolveFrom, Option.some.injEq] at hres
      subst old
      rfl
  | cons entry path ih =>
      rcases entry with ⟨step, stamp⟩
      rcases resolveFrom_cons_some hres with ⟨child, hchild, hstamp, htail⟩
      simp [List.cons_append, resolveFrom, hchild, hstamp]
      exact ih child old htail

theorem updateAt_preserves (w w' : World) (p q : Place) (kind : PlaceFact)
    (f : Cell → Nat → Option (Cell × Nat)) (step : updateAt w p f = some w')
    (old new : Cell) (next : Nat) (rootWorld : World) (root : Cell)
    (hres : resolve w p = some old) (hf : f old w.clock = some (new, next))
    (hc : rootCell w p.root = some root) (htail : resolveFrom root p.path = some old)
    (hr : replaceRoot w p.root (updatePath root p.path new) = some rootWorld)
    (hstamp : new.stamp = old.stamp) (hobs : q = p → ObsEq kind old new)
    (hancestor : q.root ≠ p.root ∨
      ((∃ value, kind = .val value) → ¬ PathPrefix q.path p.path ∨ q.path = p.path))
    (hchildren : ∀ suffix, q.root = p.root → q.path = p.path ++ suffix →
      (suffix = [] → ObsEq kind old new) → ∀ result,
      resolveFrom new suffix = some result →
      ∃ before, resolveFrom old suffix = some before ∧
        (Observation kind before → Observation kind result)) :
    Preserves w w' kind q := by
  have heq := updateAt_world_eq w w' p f old new next rootWorld hres hf
    (by simpa only [hc, Option.getD_some] using hr) step
  subst w'
  intro result hresult
  by_cases hroot : q.root = p.root
  · have hq : q = { root := p.root, path := q.path } := by
      cases q
      simp_all
    rw [hq] at hresult ⊢
    have hanc : (∃ value, kind = .val value) →
        ¬ PathPrefix q.path p.path ∨ q.path = p.path := by
      rcases hancestor with hdiff | hanc
      · exact (hdiff (by rw [hq])).elim
      · exact hanc
    by_cases hpre : PathPrefix p.path q.path
    · rcases hpre with ⟨suffix, hpath⟩
      rw [hpath] at hresult ⊢
      rw [resolve_replaceRoot_same w p new old hres hstamp root hc hr next suffix] at hresult
      have hobsNil : suffix = [] → ObsEq kind old new := by
        intro hs
        apply hobs
        subst suffix
        cases p
        cases q
        simp_all
      rcases hchildren suffix hroot hpath hobsNil result hresult with
        ⟨before, hbefore, hobs⟩
      refine ⟨before, ?_, hobs⟩
      simp only [resolve, hc, Option.bind]
      rw [resolveFrom_append root p.path suffix old htail]
      exact hbefore
    · by_cases hpost : PathPrefix q.path p.path
      · rcases hpost with ⟨suffix, hpath⟩
        cases suffix with
        | nil =>
            simp only [List.append_nil] at hpath
            rw [← hpath] at hresult ⊢
            have hs := resolve_replaceRoot_same w p new old hres hstamp root hc hr next []
            simp only [List.append_nil, resolveFrom, Option.some.injEq] at hs
            rw [hs] at hresult
            simp only [Option.some.injEq] at hresult
            subst result
            have hqp : q = p := by
              cases p
              cases q
              simp_all
            exact ⟨old, hres, fun ho => (hobs hqp).mp ho⟩
        | cons entry rest =>
            have hnot : ¬ PathPrefix p.path q.path := by
              intro hp
              apply hpre
              rcases hp with ⟨s, hs⟩
              refine ⟨s, ?_⟩
              have hlen := congrArg List.length hpath
              have hlen2 := congrArg List.length hs
              simp only [List.length_append, List.length_cons] at hlen hlen2
              omega
            have hval : (∃ value, kind = .val value) → ¬ PathPrefix q.path p.path := by
              intro hv hq
              rcases hanc hv with hno | he
              · exact hno ⟨entry :: rest, hpath⟩
              · have hlen := congrArg List.length he
                have hlen2 := congrArg List.length hpath
                simp only [List.length_append, List.length_cons] at hlen2
                omega
            have hresAfter : resolveFrom (updatePath root p.path new) q.path = some result := by
              change (rootCell rootWorld p.root).bind (fun cell => resolveFrom cell q.path) = some result at hresult
              rw [rootCell_replaceRoot_same w p.root _ _ hr] at hresult
              simpa only [resolve, rootCell_replaceRoot_same w p.root _ _ hr, Option.bind] using hresult
            rcases updatePath_resolve_outside root p.path new old htail hstamp kind q.path hnot hval
              hresAfter with ⟨before, hbefore, hbeforeObs⟩
            refine ⟨before, ?_, hbeforeObs.mp⟩
            simp only [resolve, hc, Option.bind]
            exact hbefore
      · have hval : (∃ value, kind = .val value) → ¬ PathPrefix q.path p.path := by
          intro hv hq
          exact hpost hq
        have hresAfter : resolveFrom (updatePath root p.path new) q.path = some result := by
          change (rootCell rootWorld p.root).bind (fun cell => resolveFrom cell q.path) = some result at hresult
          rw [rootCell_replaceRoot_same w p.root _ _ hr] at hresult
          simpa only [resolve, rootCell_replaceRoot_same w p.root _ _ hr, Option.bind] using hresult
        rcases updatePath_resolve_outside root p.path new old htail hstamp kind q.path hpre hval
          hresAfter with ⟨before, hbefore, hbeforeObs⟩
        refine ⟨before, ?_, hbeforeObs.mp⟩
        simp only [resolve, hc, Option.bind]
        exact hbefore
  · have hne : p.root ≠ q.root := Ne.symm hroot
    change resolve rootWorld q = some result at hresult
    rw [resolve_replaceRoot_other w rootWorld p.root q.root (updatePath root p.path new) hr hne] at hresult
    exact ⟨result, hresult, fun ho => ho⟩

theorem kill_sound_nothing (w w' : World) (f : Fact)
    (step : apply w .nothing = some w') (keep : killed .nothing f = false)
    (fresh : issued w f) (h : holds w f) : holds w' f := by
  simp only [apply, Option.some.injEq] at step
  subst w'
  exact h

theorem kill_sound_everything (w w' : World) (next : World) (f : Fact)
    (step : apply w (.everything next) = some w')
    (keep : killed (.everything next) f = false) (fresh : issued w f)
    (h : holds w f) : holds w' f := by
  cases f <;> simp [killed, killedWith, hits, kills, emptyKillSet] at keep

theorem mem_insertEntity_iff (entity next : Nat) (entities : List Nat) :
    entity ∈ insertEntity next entities ↔ entity = next ∨ entity ∈ entities := by
  induction entities with
  | nil => simp [insertEntity]
  | cons other rest ih =>
      by_cases he : other = next
      · subst other
        simp [insertEntity, ih]
      · by_cases hlt : next < other
        · simp [insertEntity, he, hlt, ih]
        · simp [insertEntity, he, hlt, ih, or_left_comm, or_assoc]

theorem kill_sound_spawn (w w' : World) (f : Fact)
    (step : apply w .spawn = some w') (keep : killed .spawn f = false)
    (fresh : issued w f) (h : holds w f) : holds w' f := by
  simp only [apply, Option.some.injEq] at step
  subst w'
  cases f with
  | «at» kind place =>
      cases kind <;> simpa [holds, resolve, rootCell] using h
  | installed entity name =>
      simpa [holds, componentRoot] using h
  | alive entity =>
      have hold : entity ∈ w.entities := by simpa [holds] using h
      have hmem : entity = w.born + 1 ∨ entity ∈ w.entities := Or.inr hold
      simpa [holds, mem_insertEntity_iff] using hmem
  | notAlive entity =>
      simp [killed, killedWith, hits, kills, emptyKillSet] at keep

theorem updatePath_resolve_ancestor (cell : Cell) (path : List (Step × Nat))
    (new old : Cell) (hres : resolveFrom cell path = some old)
    (hnew : new.stamp = old.stamp) (q : List (Step × Nat))
    (hprefix : PathPrefix q path) {result : Cell}
    (hq : resolveFrom cell q = some result) :
    ∃ after, resolveFrom (updatePath cell path new) q = some after := by
  induction q generalizing cell old result path with
  | nil => exact ⟨updatePath cell path new, rfl⟩
  | cons entry rest ih =>
      rcases entry with ⟨step, stamp⟩
      rcases hprefix with ⟨suffix, hpath⟩
      rw [hpath] at hres
      rcases resolveFrom_cons_some hq with ⟨child, hchild, hstamp, hqtail⟩
      rcases resolveFrom_cons_some hres with ⟨oldChild, holdChild, holdStamp, htail⟩
      have hcc : oldChild = child := Option.some.inj (holdChild.symm.trans hchild)
      subst oldChild
      have hbody : cell.body.child step = some child := hchild
      have hprefixTail : PathPrefix rest (rest ++ suffix) := ⟨suffix, rfl⟩
      have hupdated := updatePath_stamp child (rest ++ suffix) new old htail hnew
      have hup := updateDirect_child cell step (updatePath child (rest ++ suffix) new) child hchild
      rw [hpath]
      simp only [List.cons_append, updatePath, hbody, resolveFrom, hup, hupdated, hstamp,
        BEq.refl, Bool.false_eq_true, ↓reduceIte]
      rcases ih child (rest ++ suffix) old htail hnew hprefixTail hqtail with ⟨after, hafter⟩
      exact ⟨after, by simpa [hupdated, hstamp] using hafter⟩

theorem updatePath_resolve_outside_exists (cell : Cell) (path : List (Step × Nat))
    (new old : Cell) (hres : resolveFrom cell path = some old)
    (hnew : new.stamp = old.stamp) (q : List (Step × Nat))
    (hnot : ¬ PathPrefix path q) (hnot' : ¬ PathPrefix q path)
    (hq : ∃ result, resolveFrom cell q = some result) :
    ∃ result, resolveFrom (updatePath cell path new) q = some result := by
  induction path generalizing cell old q with
  | nil => exact (hnot ⟨q, by simp⟩).elim
  | cons entry path ih =>
      rcases entry with ⟨step, stamp⟩
      cases q with
      | nil => exact ⟨updatePath cell ((step, stamp) :: path) new, rfl⟩
      | cons otherEntry rest =>
          rcases otherEntry with ⟨other, otherStamp⟩
          by_cases hstep : step = other
          · subst other
            rcases hq with ⟨result, hq⟩
            rcases resolveFrom_cons_some hq with ⟨qchild, hqchild, hqstamp, hqtail⟩
            rcases resolveFrom_cons_some hres with ⟨child, hchild, holdStamp, htail⟩
            have hcc : child = qchild := Option.some.inj (hchild.symm.trans hqchild)
            subst qchild
            have hstamps : stamp = otherStamp := holdStamp.symm.trans hqstamp
            have hnotTail : ¬ PathPrefix path rest := by
              rintro ⟨suffix, hs⟩
              apply hnot
              refine ⟨suffix, ?_⟩
              rw [hs]
              simp [hstamps]
            have hnotTail' : ¬ PathPrefix rest path := by
              rintro ⟨suffix, hs⟩
              apply hnot'
              refine ⟨suffix, ?_⟩
              rw [hs]
              simp [hstamps]
            have hupdated := updatePath_stamp child path new old htail hnew
            have hbody : cell.body.child step = some child := hchild
            have hup := updateDirect_child cell step (updatePath child path new) child hchild
            simp only [updatePath, hbody, resolveFrom, hup, hupdated, hstamps, BEq.refl,
              Bool.false_eq_true, ↓reduceIte]
            simp [hupdated, holdStamp, hstamps]
            exact ih child old htail hnew rest hnotTail hnotTail' ⟨result, hqtail⟩
          · simp only [updatePath]
            cases hc : cell.child step with
            | none =>
                have hbody : cell.body.child step = none := hc
                simp [updatePath, hc, hbody, resolveFrom] at hq ⊢
                exact hq
            | some child =>
                have hbody : cell.body.child step = some child := hc
                simp only [updatePath, hbody, resolveFrom]
                change ∃ result, resolveFrom (updateDirect cell step (updatePath child path new))
                  ((other, otherStamp) :: rest) = some result
                rw [resolveFrom_updateDirect_other cell step other
                  (updatePath child path new) otherStamp rest hstep]
                exact hq

theorem matchesFrom_self (set : KillSet) (path : List (Step × Nat)) (index : Nat) :
    matchesFrom set exactAlias (path.map (Pattern.is ∘ Prod.fst)) (path.map Prod.fst) index = true := by
  induction path generalizing index with
  | nil => rfl
  | cons entry path ih =>
      rcases entry with ⟨step, stamp⟩
      change matchesPattern set exactAlias (.is step) step &&
        matchesFrom set exactAlias (path.map (Pattern.is ∘ Prod.fst)) (path.map Prod.fst)
          (index + 1) = true
      have hhead : matchesPattern set exactAlias (.is step) step = true := by
        cases step <;> simp [matchesPattern, exactAlias]
      rw [hhead, ih (index + 1)]
      rfl

theorem matchesFrom_append_singleton (set : KillSet) (alias : Alias)
    (patterns : List Pattern) (steps : List Step) (last : Pattern) (step : Step) (index : Nat)
    (hlen : patterns.length = steps.length) :
    matchesFrom set alias (patterns ++ [last]) (steps ++ [step]) index = true ↔
      matchesFrom set alias patterns steps index = true ∧ matchesPattern set alias last step = true := by
  induction patterns generalizing steps index with
  | nil =>
      cases steps with
      | nil => simp [matchesFrom]
      | cons step steps => simp at hlen
  | cons pattern patterns ih =>
      cases steps with
      | nil => simp at hlen
      | cons other rest =>
          have hlen' : patterns.length = rest.length := by simpa using hlen
          simp only [List.cons_append, matchesFrom, Bool.and_eq_true_iff,
            ih rest (index + 1) hlen']
          constructor
          · rintro ⟨h1, h2, h3⟩
            exact ⟨⟨h1, h2⟩, h3⟩
          · rintro ⟨⟨h1, h2⟩, h3⟩
            exact ⟨h1, h2, h3⟩

theorem matchesFrom_prefix (set : KillSet) (q p : List (Step × Nat))
    (hprefix : PathPrefix q p) (index : Nat) :
    matchesFrom set exactAlias ((p.take q.length).map (Pattern.is ∘ Prod.fst))
      (q.map Prod.fst) index = true := by
  rcases hprefix with ⟨suffix, rfl⟩
  have ht : (q ++ suffix).take q.length = q := by
    simpa using List.take_append_of_le_length (l₁ := q) (l₂ := suffix)
      (i := q.length) (by simp)
  rw [ht]
  exact matchesFrom_self set q index

theorem pop_keep_exact_len (p : Place) (oldLength n : Nat)
    (keep : killed (.pop p oldLength) (.at (.len n) p) = false) : False := by
  simp [killed, killedWith, hits, kills, emptyKillSet, atAreas, valuesAndLen,
    Facts.has, covers, matchesFrom, matchesPattern, Place.position,
    Position.here, List.any_eq_true, Bool.and_eq_true_iff, decide_eq_true_eq] at keep
  have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
  have hf := keep hr
  have ht1 : List.take p.path.length (p.path.map (Pattern.is ∘ Prod.fst)) =
      p.path.map (Pattern.is ∘ Prod.fst) := List.take_of_length_le (by simp)
  have ht2 : List.take p.path.length (p.path.map Prod.fst) = p.path.map Prod.fst :=
    List.take_of_length_le (by simp)
  rw [ht1, ht2, matchesFrom_self] at hf
  simp at hf

theorem pop_keep_exact_val (p : Place) (oldLength : Nat) (value : Value)
    (keep : killed (.pop p oldLength) (.at (.val value) p) = false) : False := by
  simp [killed, killedWith, hits, kills, emptyKillSet, atAreas, valuesAndLen,
    Facts.has, covers, matchesFrom, matchesPattern, Place.position,
    Position.here, List.any_eq_true, Bool.and_eq_true_iff, decide_eq_true_eq] at keep
  have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
  have hf := keep hr
  have ht1 : List.take p.path.length (p.path.map (Pattern.is ∘ Prod.fst)) =
      p.path.map (Pattern.is ∘ Prod.fst) := List.take_of_length_le (by simp)
  have ht2 : List.take p.path.length (p.path.map Prod.fst) = p.path.map Prod.fst :=
    List.take_of_length_le (by simp)
  rw [ht1, ht2, matchesFrom_self] at hf
  simp at hf

theorem pop_keep_ancestor_val (p q : Place) (oldLength : Nat) (value : Value)
    (hroot : q.root = p.root)
    (hprefix : PathPrefix q.path p.path) (hne : q.path ≠ p.path)
    (keep : killed (.pop p oldLength) (.at (.val value) q) = false) : False := by
  rcases hprefix with ⟨suffix, hpath⟩
  cases suffix with
  | nil => exact hne (by simpa using hpath.symm)
  | cons entry rest =>
      have hlen : q.path.length < p.path.length := by
        rw [hpath]
        simp
      have hnot : ¬ p.path.length ≤ q.path.length := by omega
      simp [killed, killedWith, hits, kills, emptyKillSet, atAreas, valuesAndLen,
        Facts.has, covers, matchesFrom, matchesPattern, Place.position,
        Position.here, hroot, hlen, hnot, List.any_eq_true, Bool.and_eq_true_iff,
        decide_eq_true_eq] at keep
      have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
      have hf := keep hr
      simp only [← List.map_take, List.take_length] at hf
      rw [matchesFrom_prefix _ q.path p.path ⟨entry :: rest, hpath⟩] at hf
      simp at hf

theorem pop_keep_last_valid (p q : Place) (oldLength index : Nat) (stamp : Nat)
    (rest : List (Step × Nat)) (hroot : q.root = p.root)
    (hpath : q.path = p.path ++ ((.index index, stamp) :: rest))
    (hlast : index + 1 = oldLength)
    (keep : killed (.pop p oldLength) (.at .valid q) = false) : False := by
  simp [killed, killedWith, hits, kills, emptyKillSet, atAreas, valuesAndLen,
    Facts.has, covers, matchesFrom, matchesPattern, Place.position,
    Position.here, hroot, hpath, hlast, extend, List.any_eq_true, Bool.and_eq_true_iff,
    decide_eq_true_eq] at keep
  have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
  have hf := keep hr
  have ht1 : List.take (p.path.length + 1)
      ((p.path.map (Pattern.is ∘ Prod.fst)) ++ [Pattern.last]) =
      (p.path.map (Pattern.is ∘ Prod.fst)) ++ [Pattern.last] := List.take_of_length_le (by simp)
  have ht2 : List.take (p.path.length + 1)
      ((p.path.map Prod.fst) ++ Step.index index :: rest.map Prod.fst) =
      (p.path.map Prod.fst) ++ [Step.index index] := by
    rw [List.take_append]
    have ht : List.take (p.path.length + 1) (p.path.map Prod.fst) = p.path.map Prod.fst :=
      List.take_of_length_le (by simp)
    rw [ht]
    simp
  rw [ht1, ht2] at hf
  let set := kills (.pop p oldLength)
  have htrue : matchesFrom set exactAlias
      ((p.path.map (Pattern.is ∘ Prod.fst)) ++ [Pattern.last])
      ((p.path.map Prod.fst) ++ [Step.index index]) 0 = true := by
    apply (matchesFrom_append_singleton set exactAlias
      _ _ _ _ _ (by simp)).mpr
    exact ⟨matchesFrom_self set p.path 0, by
      simp [matchesPattern, exactAlias, hlast, set, kills, emptyKillSet, atAreas]⟩
  simp only [set, kills, emptyKillSet, atAreas, valuesAndLen, extend,
    Place.position, Position.here, List.map_map, Function.comp_def,
    List.cons_append, List.nil_append] at htrue hf
  rw [htrue] at hf
  contradiction

theorem pop_children (old new : Cell) (items : List Cell) (kind : PlaceFact)
    (hold : old.body = .array items)
    (hnew : new = { old with body := .array items.dropLast }) (suffix : List (Step × Nat))
    (hobs : suffix = [] → ObsEq kind old new) (result : Cell)
    (hres : resolveFrom new suffix = some result) :
      ∃ before, resolveFrom old suffix = some before ∧
        (Observation kind before → Observation kind result) := by
  cases suffix with
  | nil =>
      have ho : ObsEq kind old new := hobs rfl
      simp only [resolveFrom, Option.some.injEq] at hres
      subst result
      exact ⟨old, by simp [resolveFrom], ho.mp⟩
  | cons entry rest =>
      rcases entry with ⟨step, stamp⟩
      cases step with
      | field name => simp [hnew, hold, resolveFrom, Cell.child, Body.child] at hres
      | case tag => simp [hnew, hold, resolveFrom, Cell.child, Body.child] at hres
      | key key => simp [hnew, hold, resolveFrom, Cell.child, Body.child] at hres
      | registryKey key => simp [hnew, hold, resolveFrom, Cell.child, Body.child] at hres
      | index index =>
          simp only [resolveFrom, hnew, Cell.child, Body.child, hold,
            List.getElem?_dropLast] at hres
          by_cases hlt : index < items.length - 1
          · simp only [hlt, ↓reduceIte] at hres
            cases hget : items[index]? with
            | none => simp [hget] at hres
            | some child =>
                by_cases hs : child.stamp = stamp
                · have htail : resolveFrom child rest = some result := by
                    simpa [hget, hs] using hres
                  have hindex : index < items.length := by
                    by_cases hi : index < items.length
                    · exact hi
                    · have hle : items.length ≤ index := by omega
                      simp [hle] at hget
                  refine ⟨result, ?_, fun ho => ho⟩
                  simp only [resolveFrom, Cell.child, Body.child, hold, hget, hs,
                    BEq.refl, Bool.false_eq_true, ↓reduceIte]
                  simpa [hs] using htail
                · simp [hget, hs] at hres
          · simp [hlt, Option.bind] at hres

theorem replaceRoot_entities (w rootWorld : World) (root : Root) (new : Cell)
    (hr : replaceRoot w root new = some rootWorld) : rootWorld.entities = w.entities := by
  unfold replaceRoot at hr
  split at hr
  · simp only [Option.some.injEq] at hr
    subst rootWorld
    rfl
  · simp at hr

theorem replaceRoot_born (w rootWorld : World) (root : Root) (new : Cell)
    (hr : replaceRoot w root new = some rootWorld) : rootWorld.born = w.born := by
  unfold replaceRoot at hr
  split at hr
  · simp only [Option.some.injEq] at hr
    subst rootWorld
    rfl
  · simp at hr

theorem find?_map_preserving_fst (entries : List (Root × Cell)) (edited : Root) (new : Cell)
    (pred : Root × Cell → Bool) (hpred : ∀ r c d, pred (r, c) = pred (r, d)) :
    (entries.map fun entry => if entry.1 = edited then (edited, new) else entry).find? pred =
      (entries.find? pred).map (fun entry => if entry.1 = edited then (edited, new) else entry) := by
  induction entries with
  | nil => rfl
  | cons entry entries ih =>
      rcases entry with ⟨r, cell⟩
      by_cases he : r = edited
      · subst r
        simp only [List.map_cons, if_pos rfl, List.find?_cons]
        have hpred' : pred (edited, new) = pred (edited, cell) := hpred edited new cell
        by_cases hp : pred (edited, cell) = true
        · simp [hp, hpred']
        · simp [hp, hpred', ih]
      · simp only [List.map_cons, if_neg he, List.find?_cons]
        by_cases hp : pred (r, cell) = true
        · simp [hp, he]
        · simp [hp, ih]

theorem componentRoot_replaceRoot (w rootWorld : World) (edited : Root) (new : Cell)
    (hr : replaceRoot w edited new = some rootWorld) (entity : Nat) (name : String) :
    componentRoot rootWorld entity name = componentRoot w entity name := by
  unfold replaceRoot at hr
  split at hr
  · rename_i hany
    simp only [Option.some.injEq] at hr
    subst rootWorld
    let pred : Root × Cell → Bool := fun entry => match entry.1 with
      | .component e k _ => decide (e = entity) && decide (k = name)
      | _ => false
    change Option.map Prod.fst
      ((w.roots.map fun entry => if entry.1 = edited then (edited, new) else entry).find? pred) =
      Option.map Prod.fst (w.roots.find? pred)
    rw [find?_map_preserving_fst w.roots edited new pred (by intros; rfl)]
    cases w.roots.find? pred with
    | none => rfl
    | some entry =>
        rcases entry with ⟨r, cell⟩
        by_cases he : r = edited <;> simp [he]
  · simp at hr

theorem kill_sound_pop (w w' : World) (p : Place) (oldLength : Nat) (f : Fact)
    (step : apply w (.pop p oldLength) = some w') (keep : killed (.pop p oldLength) f = false)
    (fresh : issued w f) (h : holds w f) : holds w' f := by
  simp only [apply] at step
  rcases updateAt_some w w' p _ step with
    ⟨old, new, next, rootWorld, hres, hf, root, hc, htail, hr, heq⟩
  subst w'
  change (match old.body with
    | .array items =>
        if items.length != oldLength then none
        else some ({ old with body := .array items.dropLast }, w.clock)
    | _ => none) = some (new, next) at hf
  cases hb : old.body with
  | scalar n => simp [hb] at hf
  | record fields => simp [hb] at hf
  | sum tag data => simp [hb] at hf
  | map entries => simp [hb] at hf
  | registryMap entries => simp [hb] at hf
  | array items =>
      have hfKeep := hf
      simp only [hb] at hf
      split at hf
      · simp at hf
      · rename_i hlen
        have hlen' : items.length = oldLength := by simpa using hlen
        simp only [Option.some.injEq, Prod.mk.injEq] at hf
        rcases hf with ⟨hnew, rfl⟩
        have hstamp : new.stamp = old.stamp := by rw [← hnew]
        cases f with
        | «at» kind q =>
            have hobs : q = p → ObsEq kind old new := by
              intro hqp
              subst q
              cases kind with
              | valid => trivial
              | len n => exact (pop_keep_exact_len p oldLength n keep).elim
              | tag name => rw [← hnew]; simp [ObsEq, Observation, hb]
              | val value => exact (pop_keep_exact_val p oldLength value keep).elim
            have hancestor : q.root ≠ p.root ∨
                ((∃ value, kind = .val value) → ¬ PathPrefix q.path p.path ∨ q.path = p.path) := by
              by_cases hroot : q.root = p.root
              · exact Or.inr (by
                intro hv
                by_cases hp : PathPrefix q.path p.path
                · by_cases he : q.path = p.path
                  · exact Or.inr he
                  · rcases hv with ⟨value, rfl⟩
                    exact (pop_keep_ancestor_val p q oldLength value hroot hp he keep).elim
                · exact Or.inl hp
                )
              · exact Or.inl hroot
            have hchildren : ∀ suffix, q.root = p.root → q.path = p.path ++ suffix →
                (suffix = [] → ObsEq kind old new) → ∀ result,
                resolveFrom new suffix = some result →
                ∃ before, resolveFrom old suffix = some before ∧
                  (Observation kind before → Observation kind result) := by
              intro suffix hroot hpath hsuffix result hresult
              exact pop_children old new items kind hb hnew.symm suffix hsuffix result hresult
            have hex : kind = .valid → ∃ result, resolve { rootWorld with clock := w.clock } q = some result := by
              intro hk
              subst kind
              rcases h with ⟨oldQ, hq⟩
              by_cases hroot : q.root = p.root
              · have hqPlace : q = { root := p.root, path := q.path } := by
                  cases q
                  simp_all
                rw [hqPlace] at hq
                have hqTail : resolveFrom root q.path = some oldQ := by
                  simpa only [resolve, hc, Option.bind] using hq
                rw [hqPlace] at hqTail ⊢
                change ∃ result, resolve { rootWorld with clock := w.clock }
                  { root := p.root, path := q.path } = some result
                change resolveFrom root q.path = some oldQ at hqTail
                by_cases hpre : PathPrefix p.path q.path
                · rcases hpre with ⟨suffix, hpath⟩
                  have hqOld : resolveFrom old suffix = some oldQ := by
                    rw [hpath] at hqTail
                    rw [resolveFrom_append root p.path suffix old htail] at hqTail
                    exact hqTail
                  cases suffix with
                  | nil =>
                      have hpath' : q.path = p.path := by simpa using hpath
                      refine ⟨new, ?_⟩
                      rw [hpath']
                      have hs := resolve_replaceRoot_same w p new old hres hstamp root hc hr w.clock []
                      simp only [List.append_nil, resolveFrom, Option.some.injEq] at hs
                      rw [hs]
                  | cons entry rest =>
                      rcases entry with ⟨proj, stamp⟩
                      cases proj with
                      | field name => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                      | case tag => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                      | key key => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                      | registryKey key => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                      | index index =>
                          simp only [resolveFrom, hb, Cell.child, Body.child] at hqOld
                          cases hget : items[index]? with
                          | none => simp [hget] at hqOld
                          | some child =>
                              by_cases hs : child.stamp = stamp
                              · have hqChild : resolveFrom child rest = some oldQ := by
                                  simpa [hget, hs] using hqOld
                                have hindex : index < items.length := by
                                  by_cases hi : index < items.length
                                  · exact hi
                                  · have hle : items.length ≤ index := by omega
                                    simp [hle] at hget
                                by_cases hbefore : index < items.length - 1
                                · refine ⟨oldQ, ?_⟩
                                  have hgetElem : items[index] = child :=
                                    Option.some.inj ((List.getElem?_eq_getElem hindex).symm.trans hget)
                                  rw [hpath]
                                  rw [resolve_replaceRoot_same w p new old hres hstamp root hc hr w.clock
                                    ((.index index, stamp) :: rest)]
                                  rw [← hnew]
                                  simp [resolveFrom, hnew, Cell.child, Body.child,
                                    List.getElem?_dropLast, hbefore, hgetElem, hs, hqChild]
                                · have hlast : index + 1 = oldLength := by omega
                                  exact (pop_keep_last_valid p q oldLength index stamp rest hroot
                                    hpath hlast keep).elim
                              · simp [hget, hs] at hqOld
                · by_cases hpost : PathPrefix q.path p.path
                  · rcases updatePath_resolve_ancestor root p.path new old htail hstamp q.path hpost hqTail with
                      ⟨after, hafter⟩
                    refine ⟨after, ?_⟩
                    change (rootCell rootWorld p.root).bind (fun cell => resolveFrom cell q.path) = some after
                    rw [rootCell_replaceRoot_same w p.root _ _ hr]
                    exact hafter
                  · rcases updatePath_resolve_outside_exists root p.path new old htail hstamp q.path
                      hpre hpost ⟨oldQ, hqTail⟩ with ⟨after, hafter⟩
                    refine ⟨after, ?_⟩
                    change (rootCell rootWorld p.root).bind (fun cell => resolveFrom cell q.path) = some after
                    rw [rootCell_replaceRoot_same w p.root _ _ hr]
                    exact hafter
              · refine ⟨oldQ, ?_⟩
                change resolve rootWorld q = some oldQ
                rw [resolve_replaceRoot_other w rootWorld p.root q.root (updatePath root p.path new) hr
                  (Ne.symm hroot)]
                exact hq
            exact holds_at_of_preserves h
              (updateAt_preserves w { rootWorld with clock := w.clock } p q kind _ step old new w.clock
                rootWorld root hres hfKeep hc htail hr hstamp hobs hancestor hchildren) hex
        | installed entity name =>
            change (componentRoot rootWorld entity name).isSome = true
            rw [componentRoot_replaceRoot w rootWorld p.root (updatePath root p.path new) hr]
            simpa [holds, componentRoot_replaceRoot w rootWorld p.root
              (updatePath root p.path new) hr] using h
        | alive entity =>
            change (rootWorld.entities.contains entity) = true
            rw [replaceRoot_entities w rootWorld p.root (updatePath root p.path new) hr]
            simpa [holds, replaceRoot_entities w rootWorld p.root
              (updatePath root p.path new) hr] using h
        | notAlive entity =>
            change !(rootWorld.entities.contains entity) = true
            rw [replaceRoot_entities w rootWorld p.root (updatePath root p.path new) hr]
            simpa [holds, replaceRoot_entities w rootWorld p.root
              (updatePath root p.path new) hr] using h

theorem push_keep_exact_len (p : Place) (ty : Layout) (value : Value) (n : Nat)
    (keep : killed (.push p ty value) (.at (.len n) p) = false) : False := by
  simp [killed, killedWith, hits, kills, emptyKillSet, atAreas, valuesAndLen,
    Facts.has, covers, matchesFrom, matchesPattern, Place.position,
    Position.here, List.any_eq_true, Bool.and_eq_true_iff, decide_eq_true_eq] at keep
  have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
  have hf := keep hr
  have ht1 : List.take p.path.length (p.path.map (Pattern.is ∘ Prod.fst)) =
      p.path.map (Pattern.is ∘ Prod.fst) := List.take_of_length_le (by simp)
  have ht2 : List.take p.path.length (p.path.map Prod.fst) = p.path.map Prod.fst :=
    List.take_of_length_le (by simp)
  rw [ht1, ht2, matchesFrom_self] at hf
  simp at hf

theorem push_keep_exact_val (p : Place) (ty : Layout) (value : Value) (observed : Value)
    (keep : killed (.push p ty value) (.at (.val observed) p) = false) : False := by
  simp [killed, killedWith, hits, kills, emptyKillSet, atAreas, valuesAndLen,
    Facts.has, covers, matchesFrom, matchesPattern, Place.position,
    Position.here, List.any_eq_true, Bool.and_eq_true_iff, decide_eq_true_eq] at keep
  have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
  have hf := keep hr
  have ht1 : List.take p.path.length (p.path.map (Pattern.is ∘ Prod.fst)) =
      p.path.map (Pattern.is ∘ Prod.fst) := List.take_of_length_le (by simp)
  have ht2 : List.take p.path.length (p.path.map Prod.fst) = p.path.map Prod.fst :=
    List.take_of_length_le (by simp)
  rw [ht1, ht2, matchesFrom_self] at hf
  simp at hf

theorem push_keep_ancestor_val (p q : Place) (ty : Layout) (value observed : Value)
    (hroot : q.root = p.root) (hprefix : PathPrefix q.path p.path) (hne : q.path ≠ p.path)
    (keep : killed (.push p ty value) (.at (.val observed) q) = false) : False := by
  rcases hprefix with ⟨suffix, hpath⟩
  cases suffix with
  | nil => exact hne (by simpa using hpath.symm)
  | cons entry rest =>
      have hlen : q.path.length < p.path.length := by rw [hpath]; simp
      have hnot : ¬ p.path.length ≤ q.path.length := by omega
      simp [killed, killedWith, hits, kills, emptyKillSet, atAreas, valuesAndLen,
        Facts.has, covers, matchesFrom, matchesPattern, Place.position,
        Position.here, hroot, hlen, hnot, List.any_eq_true, Bool.and_eq_true_iff,
        decide_eq_true_eq] at keep
      have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
      have hf := keep hr
      simp only [← List.map_take, List.take_length] at hf
      rw [matchesFrom_prefix _ q.path p.path ⟨entry :: rest, hpath⟩] at hf
      simp at hf

theorem kill_sound_push (w w' : World) (p : Place) (ty : Layout) (value : Value) (f : Fact)
    (step : apply w (.push p ty value) = some w') (keep : killed (.push p ty value) f = false)
    (fresh : issued w f) (h : holds w f) : holds w' f := by
  simp only [apply] at step
  cases hmake : makeCell? value ty w.clock with
  | none => simp [hmake] at step
  | some made =>
      rcases made with ⟨freshCell, next⟩
      simp only [hmake, Option.bind_eq_bind, Option.bind_eq_some_iff] at step
      rcases step with ⟨result, hresult, hstep⟩
      cases hresult
      rcases updateAt_some w w' p _ hstep with
        ⟨old, new, next', rootWorld, hres, hf, root, hc, htail, hr, heq⟩
      subst w'
      change (match old.body with
        | .array items => some ({ old with body := .array (items ++ [freshCell]) }, next)
        | _ => none) = some (new, next') at hf
      cases hb : old.body with
      | scalar n => simp [hb] at hf
      | record fields => simp [hb] at hf
      | sum tag data => simp [hb] at hf
      | map entries => simp [hb] at hf
      | registryMap entries => simp [hb] at hf
      | array items =>
          have hfKeep := hf
          simp only [hb, Option.some.injEq, Prod.mk.injEq] at hf
          rcases hf with ⟨hnew, rfl⟩
          have hfresh := makeCell?_directFresh value ty w.clock freshCell next hmake
          have hstamp : new.stamp = old.stamp := by rw [← hnew]
          cases f with
          | «at» kind q =>
              have hobs : q = p → ObsEq kind old new := by
                intro hqp
                subst q
                cases kind with
                | valid => trivial
                | len n => exact (push_keep_exact_len p ty value n keep).elim
                | tag name => rw [← hnew]; simp [ObsEq, Observation, hb]
                | val observed => exact (push_keep_exact_val p ty value observed keep).elim
              have hancestor : q.root ≠ p.root ∨
                  ((∃ observed, kind = .val observed) →
                    ¬ PathPrefix q.path p.path ∨ q.path = p.path) := by
                by_cases hroot : q.root = p.root
                · exact Or.inr (by
                    intro hv
                    by_cases hp : PathPrefix q.path p.path
                    · by_cases he : q.path = p.path
                      · exact Or.inr he
                      · rcases hv with ⟨observed, rfl⟩
                        exact (push_keep_ancestor_val p q ty value observed hroot hp he keep).elim
                    · exact Or.inl hp)
                · exact Or.inl hroot
              have hissued : ∀ entry ∈ q.path, entry.2 ≤ w.clock := fresh.2
              have hchildren : ∀ suffix, q.root = p.root → q.path = p.path ++ suffix →
                  (suffix = [] → ObsEq kind old new) → ∀ result,
                  resolveFrom new suffix = some result →
                  ∃ before, resolveFrom old suffix = some before ∧
                    (Observation kind before → Observation kind result) := by
                intro suffix hroot hpath hsuffix result hres
                cases suffix with
                | nil =>
                    have ho : ObsEq kind old new := hsuffix rfl
                    simp only [resolveFrom, Option.some.injEq] at hres
                    subst result
                    exact ⟨old, by simp [resolveFrom], ho.mp⟩
                | cons entry rest =>
                    rcases entry with ⟨proj, stamp⟩
                    rw [← hnew] at hres
                    cases proj with
                    | field name => simp [resolveFrom, hb, Cell.child, Body.child] at hres
                    | case tag => simp [resolveFrom, hb, Cell.child, Body.child] at hres
                    | key key => simp [resolveFrom, hb, Cell.child, Body.child] at hres
                    | registryKey key => simp [resolveFrom, hb, Cell.child, Body.child] at hres
                    | index index =>
                        simp only [resolveFrom, Cell.child, Body.child, List.getElem?_append] at hres
                        by_cases hi : index < items.length
                        · simp only [hi, ↓reduceIte] at hres
                          cases hget : items[index]? with
                          | none => simp [hget] at hres
                          | some child =>
                              by_cases hs : child.stamp = stamp
                              · have htail : resolveFrom child rest = some result := by
                                  simpa [hget, hs] using hres
                                refine ⟨result, ?_, fun ho => ho⟩
                                simp only [resolveFrom, Cell.child, Body.child, hb, hget]
                                simpa [hs] using htail
                              · simp [hget, hs] at hres
                        · by_cases hieq : index = items.length
                          · subst index
                            simp only [Nat.sub_self, List.getElem?_cons_zero] at hres
                            by_cases hs : freshCell.stamp = stamp
                            · have htail : resolveFrom freshCell rest = some result := by
                                simpa [hs] using hres
                              cases rest with
                              | nil =>
                                  simp only [resolveFrom, Option.some.injEq] at htail
                                  subst result
                                  have hle : stamp ≤ w.clock := hissued (.index items.length, stamp)
                                    (by rw [hpath]; simp)
                                  have hlt := hfresh.1
                                  omega
                              | cons entry rest =>
                                  have hrest : ∀ e ∈ entry :: rest, e.2 ≤ w.clock := by
                                    intro e mem
                                    exact hissued e (by rw [hpath]; simp [mem])
                                  have hn := resolveFrom_directFresh_none hfresh hrest
                                    (path := entry :: rest) (by simp)
                                  rw [hn] at htail
                                  contradiction
                            · simp [hs] at hres
                          · have hsub : index - items.length ≠ 0 := by omega
                            simp [hi, hsub] at hres
              have hex : kind = .valid → ∃ result,
                  resolve { rootWorld with clock := next } q = some result := by
                intro hk
                subst kind
                rcases h with ⟨oldQ, hq⟩
                by_cases hroot : q.root = p.root
                · have hqPlace : q = { root := p.root, path := q.path } := by cases q; simp_all
                  rw [hqPlace] at hq
                  have hqTail : resolveFrom root q.path = some oldQ := by
                    simpa only [resolve, hc, Option.bind] using hq
                  rw [hqPlace] at hqTail ⊢
                  change ∃ result, resolve { rootWorld with clock := next }
                    { root := p.root, path := q.path } = some result
                  change resolveFrom root q.path = some oldQ at hqTail
                  by_cases hpre : PathPrefix p.path q.path
                  · rcases hpre with ⟨suffix, hpath⟩
                    have hqOld : resolveFrom old suffix = some oldQ := by
                      rw [hpath] at hqTail
                      rw [resolveFrom_append root p.path suffix old htail] at hqTail
                      exact hqTail
                    cases suffix with
                    | nil =>
                        have hpath' : q.path = p.path := by simpa using hpath
                        refine ⟨new, ?_⟩
                        rw [hpath']
                        have hs := resolve_replaceRoot_same w p new old hres hstamp root hc hr next []
                        simp only [List.append_nil, resolveFrom, Option.some.injEq] at hs
                        rw [hs]
                    | cons entry rest =>
                        rcases entry with ⟨proj, stamp⟩
                        cases proj with
                        | field name => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                        | case tag => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                        | key key => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                        | registryKey key => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                        | index index =>
                            simp only [resolveFrom, hb, Cell.child, Body.child] at hqOld
                            cases hget : items[index]? with
                            | none => simp [hget] at hqOld
                            | some child =>
                                by_cases hs : child.stamp = stamp
                                · have hqChild : resolveFrom child rest = some oldQ := by
                                    simpa [hget, hs] using hqOld
                                  have hindex : index < items.length := by
                                    by_cases hi : index < items.length
                                    · exact hi
                                    · have hle : items.length ≤ index := by omega
                                      simp [hle] at hget
                                  have hgetElem : items[index] = child :=
                                    Option.some.inj ((List.getElem?_eq_getElem hindex).symm.trans hget)
                                  refine ⟨oldQ, ?_⟩
                                  rw [hpath]
                                  rw [resolve_replaceRoot_same w p new old hres hstamp root hc hr next
                                    ((.index index, stamp) :: rest)]
                                  rw [← hnew]
                                  simpa [resolveFrom, Cell.child, Body.child,
                                    List.getElem?_append_left hindex, hget, hs] using hqChild
                                · simp [hget, hs] at hqOld
                  · by_cases hpost : PathPrefix q.path p.path
                    · rcases updatePath_resolve_ancestor root p.path new old htail hstamp q.path hpost hqTail with
                        ⟨after, hafter⟩
                      refine ⟨after, ?_⟩
                      change (rootCell rootWorld p.root).bind (fun cell => resolveFrom cell q.path) = some after
                      rw [rootCell_replaceRoot_same w p.root _ _ hr]
                      exact hafter
                    · rcases updatePath_resolve_outside_exists root p.path new old htail hstamp q.path
                        hpre hpost ⟨oldQ, hqTail⟩ with ⟨after, hafter⟩
                      refine ⟨after, ?_⟩
                      change (rootCell rootWorld p.root).bind (fun cell => resolveFrom cell q.path) = some after
                      rw [rootCell_replaceRoot_same w p.root _ _ hr]
                      exact hafter
                · refine ⟨oldQ, ?_⟩
                  change resolve rootWorld q = some oldQ
                  rw [resolve_replaceRoot_other w rootWorld p.root q.root (updatePath root p.path new) hr
                    (Ne.symm hroot)]
                  exact hq
              exact holds_at_of_preserves h
                (updateAt_preserves w { rootWorld with clock := next } p q kind _ hstep old new next
                  rootWorld root hres hfKeep hc htail hr hstamp hobs hancestor hchildren) hex
          | installed entity name =>
              change (componentRoot rootWorld entity name).isSome = true
              rw [componentRoot_replaceRoot w rootWorld p.root (updatePath root p.path new) hr]
              simpa [holds] using h
          | alive entity =>
              change (rootWorld.entities.contains entity) = true
              rw [replaceRoot_entities w rootWorld p.root (updatePath root p.path new) hr]
              simpa [holds] using h
          | notAlive entity =>
              change !(rootWorld.entities.contains entity) = true
              rw [replaceRoot_entities w rootWorld p.root (updatePath root p.path new) hr]
              simpa [holds] using h

def containerKillSet (p : Place) (member : Pattern) : KillSet :=
  KillSet.mk false (some p.root)
    (valuesAndLen p.position.here ++ [⟨extend p.position.here member, .subtree, ⟨true, false, false, false⟩⟩])
    [] [] false none

theorem container_keep_exact_len (p : Place) (member : Pattern) (n : Nat)
    (keep : hits (containerKillSet p member) exactAlias (.at (.len n) p) = false) : False := by
  simp [hits, containerKillSet, emptyKillSet, valuesAndLen,
    Facts.has, covers, matchesFrom, matchesPattern, Place.position,
    Position.here, List.any_eq_true, Bool.and_eq_true_iff, decide_eq_true_eq] at keep
  have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
  have hf := keep hr
  have ht1 : List.take p.path.length (p.path.map (Pattern.is ∘ Prod.fst)) =
      p.path.map (Pattern.is ∘ Prod.fst) := List.take_of_length_le (by simp)
  have ht2 : List.take p.path.length (p.path.map Prod.fst) = p.path.map Prod.fst :=
    List.take_of_length_le (by simp)
  rw [ht1, ht2, matchesFrom_self] at hf
  simp at hf

theorem container_keep_exact_val (p : Place) (member : Pattern) (observed : Value)
    (keep : hits (containerKillSet p member) exactAlias (.at (.val observed) p) = false) : False := by
  simp [hits, containerKillSet, emptyKillSet, valuesAndLen,
    Facts.has, covers, matchesFrom, matchesPattern, Place.position,
    Position.here, List.any_eq_true, Bool.and_eq_true_iff, decide_eq_true_eq] at keep
  have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
  have hf := keep hr
  have ht1 : List.take p.path.length (p.path.map (Pattern.is ∘ Prod.fst)) =
      p.path.map (Pattern.is ∘ Prod.fst) := List.take_of_length_le (by simp)
  have ht2 : List.take p.path.length (p.path.map Prod.fst) = p.path.map Prod.fst :=
    List.take_of_length_le (by simp)
  rw [ht1, ht2, matchesFrom_self] at hf
  simp at hf

theorem container_keep_ancestor_val (p q : Place) (member : Pattern) (observed : Value)
    (hroot : q.root = p.root) (hprefix : PathPrefix q.path p.path) (hne : q.path ≠ p.path)
    (keep : hits (containerKillSet p member) exactAlias (.at (.val observed) q) = false) : False := by
  rcases hprefix with ⟨suffix, hpath⟩
  cases suffix with
  | nil => exact hne (by simpa using hpath.symm)
  | cons entry rest =>
      have hlen : q.path.length < p.path.length := by rw [hpath]; simp
      have hnot : ¬ p.path.length ≤ q.path.length := by omega
      simp [hits, containerKillSet, emptyKillSet, valuesAndLen,
        Facts.has, covers, matchesFrom, matchesPattern, Place.position,
        Position.here, hroot, hlen, hnot, List.any_eq_true, Bool.and_eq_true_iff,
        decide_eq_true_eq] at keep
      have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
      have hf := keep hr
      simp only [← List.map_take, List.take_length] at hf
      rw [matchesFrom_prefix _ q.path p.path ⟨entry :: rest, hpath⟩] at hf
      simp at hf

theorem matchesPattern_popLength (set other : KillSet) (alias : Alias)
    (h : set.popLength = other.popLength) (pattern : Pattern) (step : Step) :
    matchesPattern set alias pattern step = matchesPattern other alias pattern step := by
  cases pattern <;> cases step <;> simp_all [matchesPattern]

theorem container_keep_member (p q : Place) (member : Pattern)
    (index : Nat) (stamp : Nat) (rest : List (Step × Nat)) (hroot : q.root = p.root)
    (hpath : q.path = p.path ++ ((.index index, stamp) :: rest))
    (hmatch : matchesPattern emptyKillSet exactAlias member (.index index) = true)
    (keep : hits (containerKillSet p member) exactAlias (.at .valid q) = false) : False := by
  simp [hits, containerKillSet, emptyKillSet, valuesAndLen,
    Facts.has, covers, matchesFrom, matchesPattern, Place.position,
    Position.here, hroot, hpath, extend, List.any_eq_true, Bool.and_eq_true_iff,
    decide_eq_true_eq] at keep
  have hr : exactAlias.mayRoot p.root p.root = true := by simp [exactAlias]
  have hf := keep hr
  have ht1 : List.take (p.path.length + 1)
      ((p.path.map (Pattern.is ∘ Prod.fst)) ++ [member]) =
      (p.path.map (Pattern.is ∘ Prod.fst)) ++ [member] := List.take_of_length_le (by simp)
  have ht2 : List.take (p.path.length + 1)
      ((p.path.map Prod.fst) ++ Step.index index :: rest.map Prod.fst) =
      (p.path.map Prod.fst) ++ [Step.index index] := by
    rw [List.take_append]
    have ht : List.take (p.path.length + 1) (p.path.map Prod.fst) = p.path.map Prod.fst :=
      List.take_of_length_le (by simp)
    rw [ht]
    simp
  rw [ht1, ht2] at hf
  let set := containerKillSet p member
  have htrue : matchesFrom set exactAlias
      ((p.path.map (Pattern.is ∘ Prod.fst)) ++ [member])
      ((p.path.map Prod.fst) ++ [Step.index index]) 0 = true := by
    apply (matchesFrom_append_singleton set exactAlias _ _ _ _ _ (by simp)).mpr
    refine ⟨matchesFrom_self set p.path 0, ?_⟩
    rw [matchesPattern_popLength set emptyKillSet exactAlias (by rfl)]
    exact hmatch
  simp only [set, containerKillSet, emptyKillSet, valuesAndLen, extend,
    Place.position, Position.here, List.map_map, Function.comp_def,
    List.cons_append, List.nil_append] at htrue hf
  rw [htrue] at hf
  simp at hf

theorem kill_sound_array (w w' : World) (e : Edit) (p : Place) (member : Pattern)
    (safe : Nat → Prop) (items items' : List Cell) (old new : Cell) (next : Nat)
    (rootWorld : World) (root : Cell) (f : Fact)
    (update : Cell → Nat → Option (Cell × Nat))
    (hstep : updateAt w p update = some w') (keep : killed e f = false)
    (fresh : issued w f) (h : holds w f)
    (hres : resolve w p = some old) (hc : rootCell w p.root = some root)
    (hf : update old w.clock = some (new, next))
    (htail : resolveFrom root p.path = some old)
    (hr : replaceRoot w p.root (updatePath root p.path new) = some rootWorld)
    (hb : old.body = .array items) (hnew : new = { old with body := .array items' })
    (hkills : kills e = containerKillSet p member)
    (hsafe_get : ∀ index, safe index → items'[index]? = items[index]?)
    (hunsafe : ∀ index, ¬ safe index →
      matchesPattern emptyKillSet exactAlias member (.index index) = true)
    (hunsafe_none : ∀ index stamp rest, ¬ safe index →
      (∀ entry ∈ p.path ++ ((.index index, stamp) :: rest), entry.2 ≤ w.clock) →
      resolveFrom new ((.index index, stamp) :: rest) = none) : holds w' f := by
  have heq : w' = { rootWorld with clock := next } := by
    exact updateAt_world_eq w w' p update old new next rootWorld hres hf
      (by simpa only [hc, Option.getD_some] using hr) hstep
  subst w'
  have hstamp : new.stamp = old.stamp := by rw [hnew]
  have keep' : hits (containerKillSet p member) exactAlias f = false := by
    simpa only [killed, killedWith, hkills] using keep
  cases f with
  | «at» kind q =>
      have hobs : q = p → ObsEq kind old new := by
        intro hqp
        subst q
        cases kind with
        | valid => trivial
        | len n => exact (container_keep_exact_len p member n keep').elim
        | tag name => rw [hnew]; simp [ObsEq, Observation, hb]
        | val observed => exact (container_keep_exact_val p member observed keep').elim
      have hancestor : q.root ≠ p.root ∨
          ((∃ observed, kind = .val observed) →
            ¬ PathPrefix q.path p.path ∨ q.path = p.path) := by
        by_cases hroot : q.root = p.root
        · exact Or.inr (by
            intro hv
            by_cases hp : PathPrefix q.path p.path
            · by_cases he : q.path = p.path
              · exact Or.inr he
              · rcases hv with ⟨observed, rfl⟩
                exact (container_keep_ancestor_val p q member observed hroot hp he keep').elim
            · exact Or.inl hp)
        · exact Or.inl hroot
      have hchildren : ∀ suffix, q.root = p.root → q.path = p.path ++ suffix →
          (suffix = [] → ObsEq kind old new) → ∀ result,
          resolveFrom new suffix = some result →
          ∃ before, resolveFrom old suffix = some before ∧
            (Observation kind before → Observation kind result) := by
        intro suffix hroot hpath hsuffix result hresAfter
        cases suffix with
        | nil =>
            have ho : ObsEq kind old new := hsuffix rfl
            simp only [resolveFrom, Option.some.injEq] at hresAfter
            subst result
            exact ⟨old, by simp [resolveFrom], ho.mp⟩
        | cons entry rest =>
            rcases entry with ⟨proj, stamp⟩
            rw [hnew] at hresAfter
            cases proj with
            | field name => simp [resolveFrom, hb, Cell.child, Body.child] at hresAfter
            | case tag => simp [resolveFrom, hb, Cell.child, Body.child] at hresAfter
            | key key => simp [resolveFrom, hb, Cell.child, Body.child] at hresAfter
            | registryKey key => simp [resolveFrom, hb, Cell.child, Body.child] at hresAfter
            | index index =>
                by_cases hs : safe index
                · simp only [resolveFrom, Cell.child, Body.child] at hresAfter
                  rw [hsafe_get index hs] at hresAfter
                  cases hget : items[index]? with
                  | none => simp [hget] at hresAfter
                  | some child =>
                      by_cases hstamp : child.stamp = stamp
                      · have htailAfter : resolveFrom child rest = some result := by
                          simpa [hget, hstamp] using hresAfter
                        refine ⟨result, ?_, fun ho => ho⟩
                        simp only [resolveFrom, Cell.child, Body.child, hb, hget]
                        simpa [hstamp] using htailAfter
                      · simp [hget, hstamp] at hresAfter
                · cases kind with
                  | valid => exact (container_keep_member p q member index stamp rest
                      hroot hpath (hunsafe index hs) keep').elim
                  | len n =>
                      have hn := hunsafe_none index stamp rest hs (by
                        intro entry mem
                        exact fresh.2 entry (by rw [hpath]; exact mem))
                      rw [← hnew] at hresAfter
                      rw [hn] at hresAfter
                      contradiction
                  | tag name =>
                      have hn := hunsafe_none index stamp rest hs (by
                        intro entry mem
                        exact fresh.2 entry (by rw [hpath]; exact mem))
                      rw [← hnew] at hresAfter
                      rw [hn] at hresAfter
                      contradiction
                  | val observed =>
                      have hn := hunsafe_none index stamp rest hs (by
                        intro entry mem
                        exact fresh.2 entry (by rw [hpath]; exact mem))
                      rw [← hnew] at hresAfter
                      rw [hn] at hresAfter
                      contradiction
      have hex : kind = .valid → ∃ result, resolve { rootWorld with clock := next } q = some result := by
        intro hk
        subst kind
        rcases h with ⟨oldQ, hq⟩
        by_cases hroot : q.root = p.root
        · have hqPlace : q = { root := p.root, path := q.path } := by cases q; simp_all
          rw [hqPlace] at hq
          have hqTail : resolveFrom root q.path = some oldQ := by
            simpa only [resolve, hc, Option.bind] using hq
          rw [hqPlace] at hqTail ⊢
          change ∃ result, resolve { rootWorld with clock := next }
            { root := p.root, path := q.path } = some result
          change resolveFrom root q.path = some oldQ at hqTail
          by_cases hpre : PathPrefix p.path q.path
          · rcases hpre with ⟨suffix, hpath⟩
            have hqOld : resolveFrom old suffix = some oldQ := by
              rw [hpath] at hqTail
              rw [resolveFrom_append root p.path suffix old htail] at hqTail
              exact hqTail
            cases suffix with
            | nil =>
                have hpath' : q.path = p.path := by simpa using hpath
                refine ⟨new, ?_⟩
                rw [hpath']
                have hs := resolve_replaceRoot_same w p new old hres hstamp root hc hr next []
                simp only [List.append_nil, resolveFrom, Option.some.injEq] at hs
                rw [hs]
            | cons entry rest =>
                rcases entry with ⟨proj, stamp⟩
                cases proj with
                | field name => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                | case tag => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                | key key => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                | registryKey key => simp [resolveFrom, hb, Cell.child, Body.child] at hqOld
                | index index =>
                    by_cases hs : safe index
                    · simp only [resolveFrom, hb, Cell.child, Body.child] at hqOld
                      cases hget : items[index]? with
                      | none => simp [hget] at hqOld
                      | some child =>
                          by_cases hchildStamp : child.stamp = stamp
                          · have hqChild : resolveFrom child rest = some oldQ := by
                              simpa [hget, hchildStamp] using hqOld
                            refine ⟨oldQ, ?_⟩
                            rw [hpath]
                            rw [resolve_replaceRoot_same w p new old hres hstamp root hc hr next
                              ((.index index, stamp) :: rest)]
                            rw [hnew]
                            simp only [resolveFrom, Cell.child, Body.child, hsafe_get index hs]
                            simpa [hget, hchildStamp] using hqChild
                          · simp [hget, hchildStamp] at hqOld
                    · exact (container_keep_member p q member index stamp rest
                        hroot hpath (hunsafe index hs) keep').elim
          · by_cases hpost : PathPrefix q.path p.path
            · rcases updatePath_resolve_ancestor root p.path new old htail hstamp q.path hpost hqTail with
                ⟨after, hafter⟩
              refine ⟨after, ?_⟩
              change (rootCell rootWorld p.root).bind (fun cell => resolveFrom cell q.path) = some after
              rw [rootCell_replaceRoot_same w p.root _ _ hr]
              exact hafter
            · rcases updatePath_resolve_outside_exists root p.path new old htail hstamp q.path
                hpre hpost ⟨oldQ, hqTail⟩ with ⟨after, hafter⟩
              refine ⟨after, ?_⟩
              change (rootCell rootWorld p.root).bind (fun cell => resolveFrom cell q.path) = some after
              rw [rootCell_replaceRoot_same w p.root _ _ hr]
              exact hafter
        · refine ⟨oldQ, ?_⟩
          change resolve rootWorld q = some oldQ
          rw [resolve_replaceRoot_other w rootWorld p.root q.root (updatePath root p.path new) hr
            (Ne.symm hroot)]
          exact hq
      exact holds_at_of_preserves h
        (updateAt_preserves w { rootWorld with clock := next } p q kind update hstep old new next
          rootWorld root hres hf hc htail hr hstamp hobs hancestor hchildren) hex
  | installed entity name =>
      change (componentRoot rootWorld entity name).isSome = true
      rw [componentRoot_replaceRoot w rootWorld p.root (updatePath root p.path new) hr]
      simpa [holds] using h
  | alive entity =>
      change (rootWorld.entities.contains entity) = true
      rw [replaceRoot_entities w rootWorld p.root (updatePath root p.path new) hr]
      simpa [holds] using h
  | notAlive entity =>
      change !(rootWorld.entities.contains entity) = true
      rw [replaceRoot_entities w rootWorld p.root (updatePath root p.path new) hr]
      simpa [holds] using h

theorem restampFromGo_getElem_before : ∀ (items : List Cell) (index clock : Nat)
    (restamped : List Cell) (next : Nat),
    restampFromGo items index clock = some (restamped, next) →
    ∀ i, i < index → restamped[i]? = items[i]?
  | [], _, _, _, _, h => by
      simp [restampFromGo] at h
      rcases h with ⟨rfl, rfl⟩
      intro i hi
      rfl
  | cell :: rest, index, clock, restamped, next, h => by
      cases index with
      | zero =>
          intro i hi
          simp at hi
      | succ index =>
          cases hrec : restampFromGo rest index clock with
          | none => simp [restampFromGo, hrec] at h
          | some tail =>
              simp [restampFromGo, hrec] at h
              rcases h with ⟨rfl, rfl⟩
              intro i hi
              cases i with
              | zero => rfl
              | succ i =>
                  simp only [List.getElem?_cons_succ]
                  exact restampFromGo_getElem_before rest index clock tail.1 tail.2 hrec i (by omega)

theorem restampFromGo_getElem_stamp_gt : ∀ (items : List Cell) (index clock : Nat)
    (restamped : List Cell) (next : Nat),
    restampFromGo items index clock = some (restamped, next) →
    ∀ j (hji : j < items.length) (hj : j < restamped.length), index ≤ j →
      clock < restamped[j].stamp
  | [], _, _, _, _, h => by
      intro j hji
      simp at hji
  | cell :: rest, index, clock, restamped, next, h => by
      cases index with
      | zero =>
          cases hrec : restampFromGo rest 0 (clock + 1) with
          | none => simp [restampFromGo, hrec] at h
          | some tail =>
              simp [restampFromGo, hrec] at h
              rcases h with ⟨rfl, rfl⟩
              intro j hji hj hindex
              cases j with
              | zero => simp
              | succ j =>
                  have htail := restampFromGo_getElem_stamp_gt rest 0 (clock + 1) tail.1 tail.2 hrec
                    j (by simpa using hji) (by simpa using hj) (by omega)
                  have hj' : j < tail.1.length := by simpa using hj
                  change clock < tail.1[j].stamp
                  omega
      | succ index =>
          cases hrec : restampFromGo rest index clock with
          | none => simp [restampFromGo, hrec] at h
          | some tail =>
              simp [restampFromGo, hrec] at h
              rcases h with ⟨rfl, rfl⟩
              intro j hji hj hindex
              cases j with
              | zero => omega
              | succ j =>
                  have hj' : j < tail.1.length := by simpa using hj
                  change clock < tail.1[j].stamp
                  exact restampFromGo_getElem_stamp_gt rest index clock tail.1 tail.2 hrec
                    j (by simpa using hji) (by simpa using hj) (by omega)

theorem restampFromGo_length : ∀ (items : List Cell) (index clock : Nat)
    (restamped : List Cell) (next : Nat),
    restampFromGo items index clock = some (restamped, next) → restamped.length = items.length
  | [], _, _, _, _, h => by
      simp [restampFromGo] at h
      rcases h with ⟨rfl, rfl⟩
      rfl
  | cell :: rest, index, clock, restamped, next, h => by
      cases index with
      | zero =>
          cases hrec : restampFromGo rest 0 (clock + 1) with
          | none => simp [restampFromGo, hrec] at h
          | some tail =>
              simp [restampFromGo, hrec] at h
              rcases h with ⟨rfl, rfl⟩
              have hlen := restampFromGo_length rest 0 (clock + 1) tail.1 tail.2 hrec
              simpa only [List.length_cons] using congrArg Nat.succ hlen
      | succ index =>
          cases hrec : restampFromGo rest index clock with
          | none => simp [restampFromGo, hrec] at h
          | some tail =>
              simp [restampFromGo, hrec] at h
              rcases h with ⟨rfl, rfl⟩
              have hlen := restampFromGo_length rest index clock tail.1 tail.2 hrec
              simpa only [List.length_cons] using congrArg Nat.succ hlen

theorem kill_sound_insert (w w' : World) (p : Place) (index : Nat) (ty : Layout)
    (value : Value) (f : Fact) (step : apply w (.insert p index ty value) = some w')
    (keep : killed (.insert p index ty value) f = false) (fresh : issued w f)
    (h : holds w f) : holds w' f := by
  simp only [apply] at step
  cases hmake : makeCell? value ty w.clock with
  | none => simp [hmake] at step
  | some made =>
      rcases made with ⟨freshCell, allocated⟩
      simp only [hmake, Option.bind_eq_bind, Option.bind_eq_some_iff] at step
      rcases step with ⟨result, hresult, hstep⟩
      cases hresult
      rcases updateAt_some w w' p _ hstep with
        ⟨old, new, next, rootWorld, hres, hf, root, hc, htail, hr, heq⟩
      change (match old.body with
        | .array items =>
            if index > items.length then none else
              (restampFrom (items.insertIdx index freshCell) index allocated).bind fun made =>
                some ({ old with body := .array made.1 }, made.2)
        | _ => none) = some (new, next) at hf
      cases hb : old.body with
      | scalar n => simp [hb] at hf
      | record fields => simp [hb] at hf
      | sum tag data => simp [hb] at hf
      | map entries => simp [hb] at hf
      | registryMap entries => simp [hb] at hf
      | array items =>
          have hfKeep := hf
          simp only [hb] at hf
          split at hf
          · simp at hf
          · rename_i hindex
            simp only [Option.bind_eq_some_iff] at hf
            rcases hf with ⟨made, hmade, hfinal⟩
            have hrestamp := hmade
            simp only [Option.some.injEq, Prod.mk.injEq] at hfinal
            rcases hfinal with ⟨hnew, rfl⟩
            have hnone : ∀ i stamp rest, ¬ i < index →
                (∀ entry ∈ p.path ++ ((.index i, stamp) :: rest), entry.2 ≤ w.clock) →
                resolveFrom new ((.index i, stamp) :: rest) = none := by
              intro i stamp rest hn hissued
              have hiorigin : index ≤ i := by omega
              rw [← hnew]
              simp only [resolveFrom, Cell.child, Body.child]
              cases hget : made.1[i]? with
              | none => rfl
              | some child =>
                  by_cases hs : child.stamp = stamp
                  · exfalso
                    have hlen : i < made.1.length := by
                      rcases List.getElem?_eq_some_iff.mp hget with ⟨hlen, _⟩
                      exact hlen
                    have hsource : i < (items.insertIdx index freshCell).length := by
                      rw [← restampFromGo_length (items.insertIdx index freshCell) index allocated
                        made.1 made.2 hrestamp]
                      exact hlen
                    have hgt := restampFromGo_getElem_stamp_gt (items.insertIdx index freshCell)
                      index allocated made.1 made.2 hrestamp i hsource hlen hiorigin
                    have hle : stamp ≤ w.clock := hissued (.index i, stamp) (by simp)
                    have hclock : w.clock ≤ allocated :=
                      makeCell?_clock_mono value ty w.clock freshCell allocated hmake
                    have hgetElem : made.1[i] = child :=
                      Option.some.inj ((List.getElem?_eq_getElem hlen).symm.trans hget)
                    rw [← hgetElem] at hs
                    omega
                  · simp [hget, hs]
            apply kill_sound_array w w' (.insert p index ty value) p (.fromIndex index)
              (fun i => i < index) items made.1 old new made.2 rootWorld root f
              (fun old clock => match old.body with
                | .array items =>
                    if index > items.length then none else
                      (restampFrom (items.insertIdx index freshCell) index allocated).bind fun made =>
                        some ({ old with body := .array made.1 }, made.2)
                | _ => none)
              hstep keep fresh h hres hc (by
                change (match old.body with
                  | .array items =>
                      if index > items.length then none else
                        (restampFrom (items.insertIdx index freshCell) index allocated).bind fun made =>
                          some ({ old with body := .array made.1 }, made.2)
                  | _ => none) = some (new, made.2)
                simpa only [hb, hindex, ↓reduceIte] using hfKeep)
              htail hr hb hnew.symm rfl
            · intro i hi
              rw [restampFromGo_getElem_before (items.insertIdx index freshCell) index allocated
                made.1 made.2 hrestamp i hi]
              simp [List.getElem?_insertIdx, hi]
            · intro i hi
              simp only [matchesPattern, exactAlias]
              simp [show index ≤ i by omega]
            · exact hnone

theorem kill_sound_erase (w w' : World) (p : Place) (index : Nat) (f : Fact)
    (step : apply w (.erase p index) = some w') (keep : killed (.erase p index) f = false)
    (fresh : issued w f) (h : holds w f) : holds w' f := by
  simp only [apply] at step
  rcases updateAt_some w w' p _ step with
    ⟨old, new, next, rootWorld, hres, hf, root, hc, htail, hr, heq⟩
  change (match old.body with
    | .array items =>
        if index ≥ items.length then none else
          (restampFrom (items.eraseIdx index) index w.clock).bind fun made =>
            some ({ old with body := .array made.1 }, made.2)
    | _ => none) = some (new, next) at hf
  cases hb : old.body with
  | scalar n => simp [hb] at hf
  | record fields => simp [hb] at hf
  | sum tag data => simp [hb] at hf
  | map entries => simp [hb] at hf
  | registryMap entries => simp [hb] at hf
  | array items =>
      have hfKeep := hf
      simp only [hb] at hf
      split at hf
      · simp at hf
      · rename_i hindex
        simp only [Option.bind_eq_some_iff] at hf
        rcases hf with ⟨made, hrestamp, hfinal⟩
        simp only [Option.some.injEq, Prod.mk.injEq] at hfinal
        rcases hfinal with ⟨hnew, rfl⟩
        have hnone : ∀ i stamp rest, ¬ i < index →
            (∀ entry ∈ p.path ++ ((.index i, stamp) :: rest), entry.2 ≤ w.clock) →
            resolveFrom new ((.index i, stamp) :: rest) = none := by
          intro i stamp rest hn hissued
          have hiorigin : index ≤ i := by omega
          rw [← hnew]
          simp only [resolveFrom, Cell.child, Body.child]
          cases hget : made.1[i]? with
          | none => rfl
          | some child =>
              by_cases hs : child.stamp = stamp
              · exfalso
                have hlen : i < made.1.length := by
                  rcases List.getElem?_eq_some_iff.mp hget with ⟨hlen, _⟩
                  exact hlen
                have hsource : i < (items.eraseIdx index).length := by
                  rw [← restampFromGo_length (items.eraseIdx index) index w.clock made.1 made.2 hrestamp]
                  exact hlen
                have hgt := restampFromGo_getElem_stamp_gt (items.eraseIdx index)
                  index w.clock made.1 made.2 hrestamp i hsource hlen hiorigin
                have hle : stamp ≤ w.clock := hissued (.index i, stamp) (by simp)
                have hgetElem : made.1[i] = child :=
                  Option.some.inj ((List.getElem?_eq_getElem hlen).symm.trans hget)
                rw [← hgetElem] at hs
                omega
              · simp [hget, hs]
        apply kill_sound_array w w' (.erase p index) p (.fromIndex index)
          (fun i => i < index) items made.1 old new made.2 rootWorld root f
          (fun old clock => match old.body with
            | .array items =>
                if index ≥ items.length then none else
                  (restampFrom (items.eraseIdx index) index w.clock).bind fun made =>
                    some ({ old with body := .array made.1 }, made.2)
            | _ => none)
          step keep fresh h hres hc (by
            change (match old.body with
              | .array items =>
                  if index ≥ items.length then none else
                    (restampFrom (items.eraseIdx index) index w.clock).bind fun made =>
                      some ({ old with body := .array made.1 }, made.2)
              | _ => none) = some (new, made.2)
            simpa only [hb, hindex, ↓reduceIte] using hfKeep)
          htail hr hb hnew.symm rfl
        · intro i hi
          rw [restampFromGo_getElem_before (items.eraseIdx index) index w.clock
            made.1 made.2 hrestamp i hi]
          simp [List.getElem?_eraseIdx, hi]
        · intro i hi
          simp only [matchesPattern, exactAlias]
          simp [show index ≤ i by omega]
        · exact hnone

theorem kill_sound_sort (w w' : World) (p : Place) (f : Fact)
    (step : apply w (.sort p) = some w') (keep : killed (.sort p) f = false)
    (fresh : issued w f) (h : holds w f) : holds w' f := by
  simp only [apply] at step
  rcases updateAt_some w w' p _ step with
    ⟨old, new, next, rootWorld, hres, hf, root, hc, htail, hr, heq⟩
  change (match old.body with
    | .array items =>
        if !sortable items then none else
          (restampFrom (insertionSort (fun a b =>
            match scalarValue a, scalarValue b with
            | some a, some b => decide (a ≤ b)
            | _, _ => false) items) 0 w.clock).bind fun made =>
            some ({ old with body := .array made.1 }, made.2)
    | _ => none) = some (new, next) at hf
  cases hb : old.body with
  | scalar n => simp [hb] at hf
  | record fields => simp [hb] at hf
  | sum tag data => simp [hb] at hf
  | map entries => simp [hb] at hf
  | registryMap entries => simp [hb] at hf
  | array items =>
      have hfKeep := hf
      simp only [hb] at hf
      split at hf
      · simp at hf
      · rename_i hsortable
        simp only [Option.bind_eq_some_iff] at hf
        rcases hf with ⟨made, hrestamp, hfinal⟩
        simp only [Option.some.injEq, Prod.mk.injEq] at hfinal
        rcases hfinal with ⟨hnew, rfl⟩
        have hnone : ∀ i stamp rest, ¬ False →
            (∀ entry ∈ p.path ++ ((.index i, stamp) :: rest), entry.2 ≤ w.clock) →
            resolveFrom new ((.index i, stamp) :: rest) = none := by
          intro i stamp rest hn hissued
          rw [← hnew]
          simp only [resolveFrom, Cell.child, Body.child]
          cases hget : made.1[i]? with
          | none => rfl
          | some child =>
              by_cases hs : child.stamp = stamp
              · exfalso
                have hlen : i < made.1.length := by
                  rcases List.getElem?_eq_some_iff.mp hget with ⟨hlen, _⟩
                  exact hlen
                have hsource : i < (insertionSort (fun a b =>
                    match scalarValue a, scalarValue b with
                    | some a, some b => decide (a ≤ b)
                    | _, _ => false) items).length := by
                  rw [← restampFromGo_length _ 0 w.clock made.1 made.2 hrestamp]
                  exact hlen
                have hgt := restampFromGo_getElem_stamp_gt _ 0 w.clock made.1 made.2 hrestamp
                  i hsource hlen (Nat.zero_le i)
                have hle : stamp ≤ w.clock := hissued (.index i, stamp) (by simp)
                have hgetElem : made.1[i] = child :=
                  Option.some.inj ((List.getElem?_eq_getElem hlen).symm.trans hget)
                rw [← hgetElem] at hs
                omega
              · simp [hget, hs]
        apply kill_sound_array w w' (.sort p) p .anyMember
          (fun _ => False) items made.1 old new made.2 rootWorld root f
          (fun old clock => match old.body with
            | .array items =>
                if !sortable items then none else
                  (restampFrom (insertionSort (fun a b =>
                    match scalarValue a, scalarValue b with
                    | some a, some b => decide (a ≤ b)
                    | _, _ => false) items) 0 w.clock).bind fun made =>
                    some ({ old with body := .array made.1 }, made.2)
            | _ => none)
          step keep fresh h hres hc (by
            change (match old.body with
              | .array items =>
                  if !sortable items then none else
                    (restampFrom (insertionSort (fun a b =>
                      match scalarValue a, scalarValue b with
                      | some a, some b => decide (a ≤ b)
                      | _, _ => false) items) 0 w.clock).bind fun made =>
                      some ({ old with body := .array made.1 }, made.2)
              | _ => none) = some (new, made.2)
            simpa only [hb, hsortable, ↓reduceIte] using hfKeep)
          htail hr hb hnew.symm rfl
        · intro i hi
          exact False.elim hi
        · intro i hi
          rfl
        · exact hnone

theorem kill_sound_clear (w w' : World) (p : Place) (f : Fact)
    (step : apply w (.clear p) = some w') (keep : killed (.clear p) f = false)
    (fresh : issued w f) (h : holds w f) : holds w' f := by
  simp only [apply] at step
  rcases updateAt_some w w' p _ step with
    ⟨old, new, next, rootWorld, hres, hf, root, hc, htail, hr, heq⟩
  change (match old.body with
    | .array _ => some ({ old with body := .array [] }, w.clock)
    | _ => none) = some (new, next) at hf
  cases hb : old.body with
  | scalar n => simp [hb] at hf
  | record fields => simp [hb] at hf
  | sum tag data => simp [hb] at hf
  | map entries => simp [hb] at hf
  | registryMap entries => simp [hb] at hf
  | array items =>
      have hfKeep := hf
      simp only [hb, Option.some.injEq, Prod.mk.injEq] at hf
      rcases hf with ⟨hnew, rfl⟩
      apply kill_sound_array w w' (.clear p) p .anyMember
        (fun _ => False) items [] old new w.clock rootWorld root f
        (fun old clock => match old.body with
          | .array _ => some ({ old with body := .array [] }, w.clock)
          | _ => none)
        step keep fresh h hres hc (by
          change (match old.body with
            | .array _ => some ({ old with body := .array [] }, w.clock)
            | _ => none) = some (new, w.clock)
          simpa only [hb] using hfKeep)
        htail hr hb hnew.symm rfl
      · intro i hi
        exact False.elim hi
      · intro i hi
        rfl
      · intro i stamp rest hn hissued
        rw [← hnew]
        simp [resolveFrom, hnew, Cell.child, Body.child]

end

end Faux.Mid
