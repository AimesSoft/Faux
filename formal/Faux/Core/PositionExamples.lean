import Faux.Core.RuntimeValue

namespace Faux.Core.PositionExamples

private def entitySwap : Option Bool := do
  let key : Id := Id.named "test" "C"
  let first := ({} : Heap).install 1 key (basic 7)
  let (old,_) ← first.perform (.form (← first.components.lookup (1,key)) [])
  let last := first.install 1 key (basic 7)
  let (fresh,_) ← last.perform (.form (← last.components.lookup (1,key)) [])
  return old.root != fresh.root && (last.machines.read old).isNone && last.machines.read fresh == some (basic 7)

private def mapEdits : Option Bool := do
  let key := basic 9
  let code := 9
  let start := ({} : Heap).localCell (family [(code,row 0 key (basic 1))])
  let (table,_) ← start.perform (.form 1 [])
  let (entry,_) ← start.perform (.project table (.key code))
  let (item,_) ← start.perform (.project entry (.field "value"))
  let (_,changed) ← start.perform (.putKey table code (row 0 key (basic 2)))
  let (_,extra) ← changed.perform (.putKey table 0 (row 1 (basic 0) (basic 3)))
  let (_,removed) ← extra.perform (.edit table (.eraseKey code))
  let (_,last) ← removed.perform (.putKey table code (row 2 key (basic 2)))
  return extra.machines.read item == some (basic 2) && (last.machines.read item).isNone

private def fieldReplace : Option Bool := do
  let record := fun n => product [("xs",sequence [basic n]),("flag",someVal (basic n))]
  let start := ({} : Heap).localCell (product [("record",record 1)])
  let (field,_) ← start.perform (.form 1 [.field "record"])
  let (old,_) ← start.perform (.form 1 [.field "record",.field "xs",.idx 0])
  let (arm,_) ← start.perform (.form 1 [.field "record",.field "flag",.arm "some"])
  let (_,last) ← start.perform (.edit field (.assign (record 2)))
  return (last.machines.read old).isNone && last.machines.read arm == some (basic 2)

example : entitySwap = some true := by decide
example : mapEdits = some true := by decide
example : fieldReplace = some true := by decide

end Faux.Core.PositionExamples
