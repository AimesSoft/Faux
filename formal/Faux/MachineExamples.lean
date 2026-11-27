import Faux.Machine

namespace Faux.B.Tests

def num (n : Nat) := Term.lit (basic n)
def app (f : Prim) (xs : List Term) := Term.call (.fn f) xs
def start (value : Val) (frames : List (List Term)) (program : Program := []) : Config :=
  ⟨program, .boundary ⟨Exec.init value, [], [], 0⟩, frames⟩
def inspectRun : Nat → Config → List Obs × Config
  | 0, c => ([], c)
  | n+1, c => match step c with
    | .halt => ([], c)
    | .next obs next => let (tail, last) := inspectRun n next; (obs :: tail, last)
def committed (c : Config) := match c.phase with
  | .boundary st => some (st.heap.value, st.events, st.frame)
  | _ => none
def stopped (c : Config) := match c.phase with
  | .faulted st err => some (err, st.events, st.frame)
  | _ => none

def rhs : Decl := ⟨[], .bind (app .write [.root, num 40]) (num 2)⟩
def compound := Term.bind .root (.bind (app .read [.var 0])
  (app .write [.var 1, app .add [.var 0, app (.user 0) []]]))
theorem compound12 : committed (inspectRun 80 (start (basic 10) [[compound]] [rhs])).2 =
    some (basic 12, [], 1) := by decide

def first := app (.project (.idx 0)) [.root]
def stale (body : Term) := Term.bind first (.bind (app (.edit (.eraseSeq 0)) [.root]) body)
def ignoreLoc : Decl := ⟨[.inoutArg], num 0⟩
def staleCall (body : Term) := (inspectRun 80 (start (sequence [basic 3]) [[stale body]] [ignoreLoc])).2
theorem bare_and_dead : committed (staleCall (app (.user 0) [.var 1])) = some (sequence [], [], 1) ∧
    stopped (staleCall (app .read [.var 1])) = some (.invalidLocation, [], 0) := by decide

def pair : Decl := ⟨[.inoutArg,.inoutArg], app .divide [num 7,num 0]⟩
def checkArgs (body : Term) := stopped (inspectRun 100 (start (sequence [basic 3]) [[body]] [pair])).2
theorem argumentFaults : checkArgs (app (.user 0) [.root, first]) = some (.overlappingInout, [], 0) ∧
    checkArgs (stale (app (.user 0) [.var 1, app (.project (.idx 0)) [.var 1]])) =
      some (.invalidLocation, [], 0) := by decide

def privateEmit := Term.bind (app .emit [num 9]) (app .emit [app .publicCount []])
def observeCount := app .emit [app .publicCount []]
def boom := app .divide [num 4,num 0]
theorem publishRollback : committed (inspectRun 100 (start (basic 1) [[privateEmit,observeCount]])).2 =
    some (basic 1,[9,0,2],1) ∧ stopped (inspectRun 100 (start (basic 1) [[privateEmit,observeCount,boom]])).2 =
    some (.zeroDivisor,[],0) := by decide

def owner : Task := ⟨.eval (.bind .yieldTask (app (.user 0) [num 5])) [], [], [5]⟩
def resourceRun : Config := ⟨[⟨[.consume], app .emit [num 5]⟩],
  .boundary ⟨Exec.init (basic 1), [], [owner], 0⟩,
  [[], [boom]]⟩

mutual
def frameOwners : K → List Nat
  | .arg _ _ _ _ _ moves | .leave moves => moves
  | .continueWith inner => stackOwners inner
  | _ => []
def stackOwners : List K → List Nat
  | [] => []
  | head :: rest => frameOwners head ++ stackOwners rest
end
def taskOwners (task : Task) := task.owned ++ stackOwners task.stack ++
  (match task.control with | .invoke _ _ moves => moves | _ => [])
def workingOwners (tx : Tx) := tx.work.sleeping.flatMap taskOwners ++ tx.jobs.flatMap
  (fun | .wake task => taskOwners task | .start _ => [])
def liveOwners (config : Config) := match config.phase with
  | .boundary store | .faulted store _ => store.sleeping.flatMap taskOwners
  | .running seg => taskOwners seg.task ++ workingOwners seg.tx
  | .schedule tx => workingOwners tx
def uniqueDuring : Nat → Config → Bool
  | 0, c => (liveOwners c).Nodup
  | n+1, c => decide (liveOwners c).Nodup && match step c with
    | .halt => true | .next _ next => uniqueDuring n next
def marker : Obs → List Nat
  | .silent => [] | .suspend _ => [1] | .commit _ => [2] | .resume => [3] | .done _ => [4] | .fault _ => [5]
def resourceCheck : Bool :=
  let (obs,c) := inspectRun 100 resourceRun
  match c.phase with
  | .faulted st .zeroDivisor => match st.sleeping with
    | [saved] => saved.owned == [5] && st.events == [] && st.frame == 1 &&
        obs.flatMap marker == [3,1,2,3,4,5] && obs.any (fun | .done es => es == [5] | _ => false)
    | _ => false
  | _ => false
theorem suspendConsumeRollback : resourceCheck = true ∧ uniqueDuring 100 resourceRun = true := by decide +kernel

theorem exactRollback : let expected := (inspectRun 5 resourceRun).2;
    (inspectRun 100 resourceRun).2.phase = (match expected.phase with
      | .boundary saved => .faulted saved .zeroDivisor | other => other) := by rfl

theorem nearestHandler : let fire := app (.op 1) [num 7];
    let body := Term.handle 1 (.handle 1 (.handle 2 fire (num 0)) (app .add [.var 0,num 1])) (num 99);
    committed (inspectRun 90 (start (basic 1) [[app .emit [body]]])).2 = some (basic 1,[8],1) := by decide

-- False formulation of D5: no Loc equal to a Loc formed in an abandoned attempt may occur later.
theorem sameRootDifferentFormation : let before := Exec.init (basic 10);
    let attempt := before.apply ⟨[], .assign (basic 40)⟩;
    let form := fun (heap : Exec) => capture (fun path => getSlot path heap.slots) 0 [];
    form before = some ⟨0, [], 0⟩ ∧ form attempt = form before := by decide

end Faux.B.Tests
