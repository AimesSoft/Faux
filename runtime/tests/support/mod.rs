#![allow(dead_code)]
use faux_runtime::*;
macro_rules! world_contract {
    ($(fn $name:ident($self:ident: $receiver:ty $(, $arg:ident: $ty:ty)*) -> $out:ty;)*) => {
        pub trait TestWorld: Default { $(fn $name($self: $receiver $(, $arg:$ty)*) -> $out;)* }
        macro_rules! implement { ($world:ty) => { impl TestWorld for $world { $(fn $name($self: $receiver $(, $arg:$ty)*) -> $out { <$world>::$name($self $(,$arg)*) })* } } }
        implement!(Fast); implement!(Oracle);
    }
}
world_contract! {
fn declare(self: &mut Self,kind:Kind,decl:&Declaration) -> ();
fn begin(self: &mut Self) -> ();
fn finish(self: &mut Self,rollback:bool) -> ();
fn frame(self: &Self) ->u64;
fn random(self: &mut Self) ->u64;
fn next_input(self: &mut Self) ->u64;
fn spawn(self: &mut Self) ->u64;
fn resource(self: &mut Self,id:Id,value:&Value) ->Place;
fn local(self: &mut Self,activation:u64,id:Id,value:&Value) ->Place;
fn leave(self: &mut Self,activation:u64) -> ();
fn component(self: &Self,born:u64,id:Id) ->Result<Root>;
fn install(self: &mut Self,born:u64,id:Id,value:&Value) ->Result<Root>;
fn detach(self: &mut Self,born:u64,id:Id) ->Result<()>;
fn destroy(self: &mut Self,born:u64) ->Result<()>;
fn place(self: &Self,root:Root) ->Result<Place>;
fn project(self: &Self,place:&Place,step:Step) ->Result<Place>;
fn read(self: &Self,place:&Place) ->Result<Value>;
fn try_read(self: &Self,place:&Place) ->Option<Value>;
fn edit(self: &mut Self,place:&Place,edit:&Edit) ->Result<Option<Value>>;
fn open(self: &mut Self,query:&Query) ->Cursor;
fn next_born(self: &Self,cursor:&mut Cursor) ->Option<u64>;
fn row(self: &Self,cursor:&mut Cursor) ->Option<Row>;
fn enqueue(self: &mut Self,segment:u64,packet:Packet) ->Serial;
fn publish(self: &mut Self,segment:u64) -> ();
fn packets(self: &Self) ->impl Iterator<Item=(Serial,&Envelope)>;
fn events(self: &Self,segment:u64,id:Id) ->impl Iterator<Item=&Value>;
fn resume(self: &mut Self,id:Serial,session:&str,schemas:&[ResumeKey]) ->Result<Continuation>;
}
