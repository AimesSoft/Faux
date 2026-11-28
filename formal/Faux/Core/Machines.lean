import Faux.Core.Link
import Faux.EditFrame

namespace Faux.Core

abbrev Table (key val : Type) := List (key × val)
def put [BEq κ] (pairs : Table κ α) (key : κ) (v : α) := (key,v) :: pairs.filter (·.1 != key)

abbrev Machines := Nat → Option Exec

def Machines.set (machines : Machines) (root : Nat) (state : Option Exec) : Machines :=
  fun index => if index = root then state else machines index

def Machines.form (machines : Machines) (root : Nat) (path : Path := []) : Option Loc := do
  let state ← machines root
  capture (getSlot · state.slots) root path

def Machines.extend (machines : Machines) (base : Loc) (step : Step) : Option Loc := do
  let state ← machines base.root
  projectAt (getSlot · state.slots) state.value base.root base step

def Machines.read (machines : Machines) (loc : Loc) : Option Val := do
  let state ← machines loc.root
  state.resolve loc.root loc

def Machines.edit (machines : Machines) (loc : Loc) (action : Action) : Option Machines := do
  let state ← machines loc.root
  let next ← state.checkedApply loc.root loc action
  return machines.set loc.root (some next)

def upsertAction (old : Val) (key : Nat) (value : Val) : Action :=
  if (header old [.key key]).isSome then .overwriteKey key value else .insertKey key value

def Machines.putKey (machines : Machines) (loc : Loc) (key : Nat) (value : Val) : Option Machines := do
  let old ← machines.read loc
  machines.edit loc (upsertAction old key value)

end Faux.Core
