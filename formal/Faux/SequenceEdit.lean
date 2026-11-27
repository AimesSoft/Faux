import Faux.Schema

namespace Faux

theorem lookup_append (xs ys : Val) (addr : Path) :
    header (xs ++ ys) addr = (header xs addr).or (header ys addr) := by
  induction xs with
  | nil => rfl
  | cons head tail ih => obtain ⟨path,cell⟩ := head; by_cases eq : addr = path <;> simp_all [header,getSlot]

theorem lookup_under (xs : Val) (part : Step) (addr : Path) :
    header (under [part] xs) addr = match addr with
      | first :: tail => if first = part then header xs tail else none
      | [] => none := by
  cases addr <;> induction xs with
  | nil => simp [under,header,getSlot]
  | cons entry tail ih => obtain ⟨path,cell⟩ := entry; simp_all [under,header,getSlot] <;> grind

private def blocks (xs : List Val) (start : Nat) : Val :=
  (xs.zipIdx start).flatMap fun (val,index) => under [.idx index] val

private theorem lookup_blocks (xs : List Val) (start : Nat) (addr : Path) :
    header (blocks xs start) addr = match addr with
      | .idx pos :: tail => if pos < start then none else xs[pos-start]?.bind (header · tail)
      | _ => none := by
  induction xs generalizing start with
  | nil => cases addr <;> simp [blocks,header,getSlot] <;> split <;> simp
  | cons first rest ih =>
    change header (under [.idx start] first ++ blocks rest (start+1)) addr = _
    rw [lookup_append, lookup_under, ih]
    cases addr with
    | nil => rfl
    | cons part tail => cases part <;> try rfl
                        rename_i pos
                        by_cases small : pos < start
                        · simp [small,show pos ≠ start by omega,show pos < start+1 by omega]
                        · by_cases eq : pos = start
                          · subst pos; simp
                          · have idx : pos-start = (pos-(start+1))+1 := by omega
                            simp [small,eq,idx,show ¬pos < start+1 by omega]

theorem sequence_header (items : List Val) (addr : Path) : header (sequence items) addr =
    match addr with
    | [] => some (.sequence items.length)
    | .idx pos :: tail => items[pos]?.bind (header · tail)
    | _ => none := by
  cases addr with
  | nil => rfl
  | cons part tail => change header (blocks items 0) (part :: tail) = _
                      cases part <;> simp [lookup_blocks]

theorem shift_header (old : Val) (index : Nat) (insert : Bool) (addr : Path) :
    header (shiftSeq old index insert) addr = match addr with
    | .idx pos :: tail => if pos < index then header old addr else if insert then
        (if pos = index then none else header old (.idx (pos-1) :: tail))
        else header old (.idx (pos+1) :: tail)
    | _ => none := by
  induction old with
  | nil => cases addr with
           | nil => rfl
           | cons part tail => cases part <;> simp [shiftSeq,header,getSlot]
  | cons entry rest ih =>
    obtain ⟨path,cell⟩ := entry
    cases path with
    | nil => cases addr with
      | nil => exact ih
      | cons part tail => cases part <;> simpa [shiftSeq,header,getSlot] using ih
    | cons first more =>
      cases addr with
      | nil => cases first <;> simp_all [shiftSeq,header] <;> split <;> simp_all <;> grind [getSlot]
      | cons part tail =>
        cases first <;> cases part <;> simp_all [shiftSeq,header,getSlot] <;>
          split <;> simp_all <;> grind [getSlot]

theorem resize_insert_list (same : SameValue (view pre old) (sequence items))
    (bound : index ≤ items.length) (val : Val) : SameValue
    (resize pre old items.length index (some val)).piece (sequence (items.insertIdx index val)) := by
  unfold SameValue at same; intro addr; rw [sequence_header]
  cases addr with
  | nil => simp [resize,header,getSlot,List.length_insertIdx,bound]
  | cons part tail => change header (shiftSeq (view pre old) index true ++ under [.idx index] val) _ = _
                      rw [lookup_append,shift_header,lookup_under]
                      cases part <;> try rfl
                      simp [same,sequence_header,List.getElem?_insertIdx]; grind

theorem resize_erase_list (same : SameValue (view pre old) (sequence items))
    (bound : index < items.length) : SameValue
    (resize pre old items.length index none).piece (sequence (items.eraseIdx index)) := by
  unfold SameValue at same; intro addr; rw [sequence_header]
  cases addr with
  | nil => simp [resize,header,getSlot,List.length_eraseIdx,bound]
  | cons part tail => change header (shiftSeq (view pre old) index false ++ []) _ = _
                      rw [List.append_nil,shift_header]; cases part <;> try rfl
                      simp [same,sequence_header,List.getElem?_eraseIdx]; grind

theorem resize_append_list (same : SameValue (view pre old) (sequence items)) (val : Val) :
    SameValue (resize pre old items.length items.length (some val)).piece (sequence (items ++ [val])) := by
  simpa using resize_insert_list same (Nat.le_refl _) val

end Faux
