use super::Core;
struct State { words:*mut u64, pool:*const u64, data:*mut u64, len:usize, base:*const u8, meter:[u64;3], links:[usize;4], depth:usize, fault:usize }
type Handler=unsafe fn(&mut State,usize)->u32;
impl State {
    #[inline(always)] unsafe fn step<const OP:u8>(&mut self,pc:usize)->Result<usize,u32>{unsafe {
        let operand=|index|*self.base.add(pc+index) as usize / 8;
        let word=|index|*self.words.add(operand(index));
        let store=|index,value|*self.words.add(operand(index))=value;
        let constant=|index|*self.pool.add(operand(index));
        let next=pc+4;
        match OP {
            INT|FIELD=>store(1,constant(2)), INDEX=>{let index=word(2);if index>=self.len as u64{return Err(4)}store(1,index)},
            READ=>store(1,*self.data.add(word(2) as usize)), WRITE=>*self.data.add(word(1) as usize)=word(2),
            ADD=>store(1,(word(2) as i32).checked_add(word(3) as i32).ok_or(1u32)? as u64),
            FIXADD=>store(1,(word(2) as i64).checked_add(word(3) as i64).ok_or(1u32)? as u64),
            MULIMM=>store(1,(word(2) as i32).checked_mul(constant(3) as i32).ok_or(1u32)? as u64),
            REMIMM=>store(1,((word(2) as i32)%(constant(3) as i32)) as u64),
            TOFIX=>store(1,word(2)<<32),QUARTER=>store(1,(word(2) as i64/4) as u64),
            LESS=>store(1,((word(2) as i32)<(word(3) as i32)) as u64), BRANCH=>return Ok(constant(if word(1)!=0{2}else{3}) as usize),
            CALL|NEXTFUEL|BACK=>{self.meter[0]=self.meter[0].checked_sub(1).ok_or(2u32)?;
                if OP==NEXTFUEL{self.meter[1]=self.meter[1].checked_sub(1).ok_or(3u32)?;}
                if OP!=BACK {self.links[self.depth]=next;self.depth+=1;self.meter[2]+=u64::from(OP==CALL);}
                return Ok(constant(1) as usize)},
            RETURN=>{self.depth-=1;return Ok(self.links[self.depth])}, EXIT=>return Err(0),_=>unreachable!()
        } Ok(next)
    }}
}
#[inline(never)] unsafe fn tail<const OP:u8>(state:&mut State,pc:usize)->u32 {unsafe {match state.step::<OP>(pc){Ok(next)=>TABLE[*state.base.add(next) as usize](state,next),Err(kind)=>{state.fault=pc;kind}}}}
unsafe extern "C" fn run<const TAIL:bool>(words:*mut u64,base:*const u8,pool:*const u64,meter:*mut u64,data:*mut u64,len:usize)->u32 {unsafe {
    let mut state=State{words,base,pool,data,len,meter:[*meter,*meter.add(1),*meter.add(2)],links:[0;4],depth:0,fault:0};let mut pc=0;
    let kind=if TAIL{TABLE[*base as usize](&mut state,0)}else{loop{let result=match *base.add(pc){ MATCH_ARMS };match result{Ok(next)=>pc=next,Err(kind)=>{state.fault=pc;break kind}}}};
    std::ptr::copy_nonoverlapping(state.meter.as_ptr(),meter,3);*meter.add(3)=state.fault as u64;kind
}}
pub(super) const MATCH:Core=run::<false>;
pub(super) const TAIL:Core=run::<true>;
