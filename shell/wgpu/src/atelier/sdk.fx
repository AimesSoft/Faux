// 隔离的 Faux 创作环境。游戏脚本无文件系统、网络、宿主信号或窗口句柄。
// 实现方仅开放以下四种岛内操作，模拟使用世界的本地副本。
module studio : sim
use std.game.phase
phase animate
extern fn read_cell(op:i32,x:i32,y:i32,z:i32) -> i32
extern fn ink(op:i32,a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:i32,word:Text)
extern fn roll(n:i32)->i32
extern fn negative()->Text

fn block(x:i32,y:i32,z:i32)->i32 {read_cell(0,x,y,z)}
fn top(x:i32,z:i32)->i32 {read_cell(1,x,0,z)}
fn prop(x:i32,z:i32)->i32 {read_cell(2,x,0,z)}
fn clock()->i32 {read_cell(3,0,0,0)}
fn weather()->i32 {read_cell(4,0,0,0)}
fn turn()->i32 {read_cell(5,0,0,0)}
fn focus_x()->i32 {read_cell(6,0,0,0)}
fn focus_z()->i32 {read_cell(7,0,0,0)}
// 委托的施工原点和剖面在交付时固定下来，行动回调不会受切换楼层影响。
fn focus_y()->i32 {read_cell(52,0,0,0)}
fn ceiling()->i32 {read_cell(53,0,0,0)}
fn face()->i32 {read_cell(54,0,0,0)}
fn floor_at(x:i32,z:i32,cap:i32)->i32 {read_cell(55,x,cap,z)}
fn visible_top(x:i32,z:i32)->i32 {floor_at(x,z,ceiling())}
fn marked_picture()->i32 {read_cell(56,0,0,0)}
fn marked_actor()->i32 {read_cell(57,0,0,0)}
fn marked_x()->i32 {read_cell(58,0,0,0)}
fn marked_y()->i32 {read_cell(59,0,0,0)}
fn marked_z()->i32 {read_cell(60,0,0,0)}
fn prop_y(x:i32,z:i32)->i32 {read_cell(61,x,0,z)}
fn marked_slot()->i32 {read_cell(62,0,0,0)}
// 工具由作品交付。每次释放鼠标时，按拖动路径逐格调用一次 on_use()。
fn gift(name:Text,picture:i32,radius:i32=0) {ink(31,picture,radius,0,0,0,0,0,name)}
fn brush_x()->i32 {read_cell(63,0,0,0)}
fn brush_y()->i32 {read_cell(64,0,0,0)}
fn brush_z()->i32 {read_cell(65,0,0,0)}
fn brush_face()->i32 {read_cell(66,0,0,0)}
fn reverse()->bool {read_cell(67,0,0,0)>0}
fn stroke_index()->i32 {read_cell(68,0,0,0)}
fn stroke_size()->i32 {read_cell(69,0,0,0)}
fn first_dot()->bool {stroke_index()==0}
fn last_dot()->bool {stroke_index()+1==stroke_size()}
fn owns_prop(x:i32,z:i32)->bool{read_cell(70,x,0,z)>0}
fn owns_light(x:i32,z:i32)->bool{read_cell(71,x,0,z)>0}
fn reclaim(x:i32,z:i32){
    if owns_prop(x,z){clear(x,z)}
    if owns_light(x,z){lamp(x,z,0,0)}
}
fn overwrite_others(enabled:bool){ink(32,if enabled {1}else{0},0,0,0,0,0,0,"")}
fn wash(col:i32){ink(33,col,0,0,0,0,0,0,"")}
fn dyed(id:i32,base:i32,col:i32){
    canvas(id,art_w(base),art_h(base))
    stamp(base,0,0)
    wash(col)
}
fn sea()->i32 {read_cell(8,0,0,0)}
fn current_at(x:i32,y:i32,z:i32)->i32{read_cell(26,x,y,z)}
fn spring(x:i32,y:i32,z:i32){put(x,y,z,25)}
fn magma(x:i32,y:i32,z:i32){put(x,y,z,26)}
fn stop_flow(x:i32,y:i32,z:i32){
    let m=block(x,y,z)
    if m==25 or m==26 {erase(x,y,z)}
}
fn wet(x:i32,z:i32)->bool {read_cell(9,x,0,z)>0}
fn touched()->bool {read_cell(10,0,0,0)>0}
fn touched_x()->i32 {read_cell(11,0,0,0)}
fn touched_y()->i32 {read_cell(76,0,0,0)}
fn touched_z()->i32 {read_cell(12,0,0,0)}
fn get(key:i32)->i32 {read_cell(13,key,0,0)}
fn save(key:i32,value:i32){ink(13,key,value,0,0,0,0,0,"")}
fn put(x:i32,y:i32,z:i32,m:i32){ink(1,x,y,z,m,0,0,0,"")}
fn tile(x:i32,z:i32,m:i32){put(x,max(-8,top(x,z)),z,m)}
fn erase(x:i32,y:i32,z:i32){put(x,y,z,0)}
fn fill(x:i32,y:i32,z:i32,x2:i32,y2:i32,z2:i32,m:i32){
    ink(2,x,y,z,x2,y2,z2,m,"")
}
fn mound(x:i32,z:i32,level:i32,m:i32){
    let initial=top(x,z)
    if initial>level {fill(x,level+1,z,x,initial,z,0)}
    if initial<level {fill(x,initial+1,z,x,level,z,3)}
    put(x,level,z,m)
}
fn orb(x:i32,y:i32,z:i32,r:i32,m:i32){
    ink(3,x,y,z,r,m,0,0,"")
}
// 仅清理指定地块，从 y 层到最高处。下方有落差则补土，地下通道原样保留。
fn level_site(x:i32,y:i32,z:i32,x2:i32,z2:i32,m:i32=1){
    demolish(x,y,z,x2,23,z2)
    for i in min(x,x2)..(max(x,x2)+1){
        for j in min(z,z2)..(max(z,z2)+1){
            purge(i,j)
            mound(i,j,y,m)
        }
    }
}
// 立体建筑。角点都含在范围内。外围圈可作墙、梁、堤坝或水道。
fn wall_ring(x:i32,y:i32,z:i32,x2:i32,y2:i32,z2:i32,m:i32){
    fill(x,y,z,x2,y2,z,m)
    fill(x,y,z2,x2,y2,z2,m)
    fill(x,y,z,x,y2,z2,m)
    fill(x2,y,z,x2,y2,z2,m)
}
// 在墙身凿出拱门。y 是脚下地面高度，沿 z 穿过时保持 z 不变。
fn arch_cut(x:i32,y:i32,z:i32,half:i32,height:i32,along_x:bool=false){
    expect(half>=0 and half<=12 and height>=1 and height<=24,"请检查门洞半宽与高度")
    for i in 0..(2*half+1){
        let d=i-half
        let a=if along_x {x}else{x+d}
        let b=if along_x {z+d}else{z}
        let cut=max(1,height-(d*d+half/2)/max(1,half))
        fill(a,y+1,b,a,y+cut,b,0)
    }
}
// 尖顶从方形出檐起，斜坡处剪掉四角，最后合在正中央一格。
fn spire_roof(x:i32,y:i32,z:i32,r:i32,m:i32){
    expect(r>=1 and r<=11,"尖顶半径为 1 到 11 格")
    for i in 0..r{
        let n=r-i
        let h=y+2*i
        fill(x-n,h,z-n,x+n,h,z+n,m)
        fill(x-n+1,h+1,z-n,x+n-1,h+1,z+n,m)
        fill(x-n,h+1,z-n+1,x+n,h+1,z+n-1,m)
    }
    put(x,y+2*r,z,m)
}
// 在沿局部 +z 的方向铺设板面，可用作桥、舱盖、可翻的展示面。
// 第 0 排就是铰链，旋转只移动其后的各排。转向为 +z、+x、-z、-x。
fn panel_vec(q:i32)->i32{match q{1=>1,3=>-1,_=>0}}
fn lay_panel(x:i32,y:i32,z:i32,half:i32,n:i32,m:i32=6,dir:i32=0){
    expect(half>=0 and half<=23 and n>=2 and n<=48 and dir>=0 and dir<=3,"请检查板面半宽、长度和方向")
    let dx=panel_vec(dir)
    let dz=panel_vec((dir+1)%4)
    fill(x-half*dz,y,z+half*dx,x+half*dz+(n-1)*dx,y,z-half*dx+(n-1)*dz,m)
}
// 整块移动真实材料。保留图案和玩家挖出的孔，绝不改写目标位置的实物。
fn pivot_panel(x:i32,y:i32,z:i32,half:i32,n:i32,up:bool,dir:i32=0)->bool{
    expect(half>=0 and half<=23 and n>=2 and n<=48 and dir>=0 and dir<=3,"请检查板面半宽、长度和方向")
    let dx=panel_vec(dir)
    let dz=panel_vec((dir+1)%4)
    for pass in 0..2{
        for i in 1..n{
            for c in 0..(2*half+1){
                let u=x+(c-half)*dz
                let v=z-(c-half)*dx
                let a=if up{i}else{0}
                let b=i-a
                let sx=u+dx*a
                let sz=v+dz*a
                let tx=u+dx*b
                let tz=v+dz*b
                if not in_island(sx,sz) or not in_island(tx,tz) or y< -8 or y+i>23{return false}
                let m=block(sx,y+b,sz)
                if m==0 {continue}
                if block(tx,y+a,tz)!=0 {return false}
                if pass==1{
                    erase(sx,y+b,sz)
                    put(tx,y+a,tz,m)
                }
            }
        }
    }
    true
}
fn plant(x:i32,z:i32,id:i32){ink(4,x,32,z,id,0,0,0,"")}
fn place(x:i32,y:i32,z:i32,id:i32){ink(4,x,y,z,id,0,0,0,"")}
fn fixture(x:i32,y:i32,z:i32)->i32{read_cell(72,x,y,z)}
fn light_at(x:i32,y:i32,z:i32)->i32{read_cell(73,x,y,z)}
fn owns_fixture(x:i32,y:i32,z:i32)->bool{read_cell(74,x,y,z)!=0}
fn owns_beam(x:i32,y:i32,z:i32)->bool{read_cell(75,x,y,z)!=0}
fn size_at(x:i32,y:i32,z:i32)->i32{read_cell(77,x,y,z)}
fn furnish(x:i32,y:i32,z:i32,id:i32,percent:i32=0){ink(34,x,y,z,id,percent,0,0,"")}
fn illuminate(x:i32,y:i32,z:i32,hue:i32,power:i32=6){ink(35,x,y,z,hue,power,0,0,"")}
fn plaque(x:i32,y:i32,z:i32,t:Text){ink(36,x,y,z,0,0,0,0,t)}
fn reclaim_at(x:i32,y:i32,z:i32){
    if owns_fixture(x,y,z){furnish(x,y,z,0)}
    if owns_beam(x,y,z){illuminate(x,y,z,0,0)}
}
fn clear(x:i32,z:i32){plant(x,z,0)}
fn lamp(x:i32,z:i32,hue:i32,power:i32=6){ink(5,x,z,hue,power,0,0,0,"")}
fn hour(h:i32){ink(6,0,h,0,0,0,0,0,"")}
fn sky(mode:i32){ink(6,1,mode,0,0,0,0,0,"")}
fn tide(level:i32){ink(6,2,level,0,0,0,0,0,"")}
fn gravity(n:i32){ink(6,3,n,0,0,0,0,0,"")}
fn wind(n:i32){ink(6,4,n,0,0,0,0,0,"")}
fn magic(n:i32){ink(6,5,n,0,0,0,0,0,"")}
fn light(n:i32){ink(6,6,n,0,0,0,0,0,"")}
fn rule(id:i32,value:i32){ink(6,id,value,0,0,0,0,0,"")}
fn burst(x:i32,y:i32,z:i32,kind:i32){ink(7,x,y,z,kind,0,0,0,"")}
fn say(t:Text){ink(8,0,0,0,0,0,0,0,t)}
fn step(t:Text){ink(9,0,0,0,0,0,0,0,t)}
fn canvas(id:i32,w:i32=32,h:i32=32){ink(10,id,w,h,0,0,0,0,"")}
fn pixel(x:i32,y:i32,col:i32){ink(11,x,y,x,y,col,0,0,"")}
fn rect(x:i32,y:i32,x2:i32,y2:i32,col:i32){ink(11,x,y,x2,y2,col,0,0,"")}
fn line(x:i32,y:i32,x2:i32,y2:i32,col:i32){ink(12,x,y,x2,y2,col,0,0,"")}
fn stamp(id:i32,x:i32,y:i32,flip:bool=false){ink(14,id,x,y,if flip {1} else {0},0,0,0,"")}
fn row(x:i32,y:i32,pattern:Text){ink(15,x,y,0,0,0,0,0,pattern)}
fn disc(x:i32,y:i32,r:i32,col:i32){ink(16,x,y,r,col,0,0,0,"")}
fn shape(fill:i32,points:Text,edge:i32=-1){ink(45,fill,edge,0,0,0,0,0,points)}
fn oval(x:i32,y:i32,rx:i32,ry:i32,col:i32,edge:i32=-1){ink(46,x,y,rx,ry,col,edge,0,"")}
fn outline(col:i32){ink(47,col,0,0,0,0,0,0,"")}
fn sprite(id:i32,x:i32,z:i32){plant(x,z,id)}
fn rgb(r:i32,g:i32,b:i32)->i32 {65536*clamp(r,0,255)+256*clamp(g,0,255)+clamp(b,0,255)}
fn note(x:i32,z:i32,text:Text){ink(17,x,z,0,0,0,0,0,text)}
fn pulse_every(n:i32){ink(18,n,0,0,0,0,0,0,"")}

fn crop(id:i32,sx:i32,sy:i32,w:i32,h:i32,x:i32,y:i32){ink(19,id,sx,sy,w,h,x,y,"")}
fn recolor(from:i32,to:i32,tolerance:i32=0){ink(20,from,to,tolerance,0,0,0,0,"")}
fn enlarge(id:i32,x:i32,y:i32,scale:i32){ink(21,id,x,y,scale,0,0,0,"")}
fn x1()->i32{read_cell(14,0,0,0)}
fn z1()->i32{read_cell(15,0,0,0)}
fn x2()->i32{read_cell(16,0,0,0)}
fn z2()->i32{read_cell(17,0,0,0)}
fn chosen()->i32{read_cell(18,0,0,0)}
fn chosen_x(i:i32)->i32{read_cell(19,i,0,0)}
fn chosen_z(i:i32)->i32{read_cell(20,i,0,0)}
fn glow(x:i32,z:i32)->i32{read_cell(21,x,0,z)}
fn option(id:i32)->i32{read_cell(22,id,0,0)}
fn purge(x:i32,z:i32){
    clear(x,z)
    lamp(x,z,0,0)
}
// 这些体积工具只看岛内格子，两个角都包含在范围内。
fn demolish(x:i32,y:i32,z:i32,x2:i32,y2:i32,z2:i32,contents:bool=true){
    ink(40,x,y,z,x2,y2,z2,if contents{1}else{0},"")
}
fn raze(x:i32,z:i32){demolish(x,-8,z,x,23,z)}
fn mold(x:i32,y:i32,z:i32,x2:i32,y2:i32,z2:i32,contents:bool=true){
    ink(41,x,y,z,x2,y2,z2,if contents{1}else{0},"")
}
fn develop(film:Text){ink(43,0,0,0,0,0,0,0,film)}
fn art_line(y:i32,palette:Text,pixels:Text){ink(44,y,0,0,0,0,0,0,palette+":"+pixels)}
fn imprint(x:i32,y:i32,z:i32,turns:i32=0,mirror:bool=false,air:bool=false){
    ink(42,x,y,z,turns,if mirror{1}else{0},if air{1}else{0},0,"")
}


fn fit(id:i32,x:i32,y:i32,w:i32,h:i32){ink(22,id,x,y,w,h,0,0,"")}
fn hop(x:i32,z:i32,height:i32=2){ink(23,x,z,height,0,0,0,0,"")}
fn hop_actor(key:i32,height:i32=2){ink(48,key,height,0,0,0,0,0,"")}
fn scale_at(x:i32,z:i32,percent:i32){ink(24,x,z,percent,0,0,0,0,"")}


fn art_w(id:i32)->i32{read_cell(23,id,0,0)}
fn art_h(id:i32)->i32{read_cell(24,id,0,0)}
fn costume(id:i32,base:i32,hat:i32=0,pack:i32=0,wing:i32=0) {
    let bw=art_w(base)
    let bh=art_h(base)
    let hw=art_w(hat)
    let hh=art_h(hat)
    let pw=art_w(pack)
    let ph=art_h(pack)
    let wings=art_w(wing)
    let space=max(wings-3,pw-4)
    let side=max(1,max(space,(hw-bw)/2))
    let w=min(96,bw+side*2)
    let seat=read_cell(51,base,0,0)
    let h=min(96,bh+max(max(0,hh-seat),ph-bh/4))
    let x=(w-bw)/2
    let y=h-bh
    canvas(id,w,h)
    if wing>0 {
        let middle=y+bh/2-art_h(wing)*2/3
        stamp(wing,x-wings+4,middle,true)
        stamp(wing,x+bw-4,middle)
    }
    if pack>0 {stamp(pack,min(w-pw,x+bw-5),max(0,y+bh/4-ph))}
    stamp(base,x,y)
    if hat>0 {stamp(hat,(w-hw)/2,max(0,y+seat-hh))}
}


fn snow_cover()->i32{read_cell(78,0,0,0)}
fn lightning()->i32{read_cell(79,0,0,0)}
fn thunder()->i32{read_cell(80,0,0,0)}
fn footsteps()->i32{read_cell(81,0,0,0)}
fn foot_x()->i32{read_cell(82,0,0,0)}
fn foot_y()->i32{read_cell(83,0,0,0)}
fn foot_z()->i32{read_cell(84,0,0,0)}
fn alice_x()->i32{read_cell(85,0,0,0)}
fn alice_z()->i32{read_cell(86,0,0,0)}
fn alice_flying()->bool{read_cell(87,0,0,0)>0}
fn visit(x:i32,z:i32,seconds:i32=6){ink(37,x,z,seconds,0,0,0,0,"")}
fn boat_x()->i32{option(12)}
fn boat_z()->i32{option(13)}
fn passing(x:i32,z:i32,radius:i32=6)->bool{
    boat_x()!=88 and abs(boat_x()-boat_z()-(x-z))<=radius
}
fn free_art()->i32{read_cell(25,0,0,0)}


// 在试作副本中，verify 在 build、update、action 之后各运行一次。
fn trial_stage()->i32{read_cell(27,0,0,0)}
fn expect(ok:bool,why:Text){
    ink(25,if ok {1}else{0},0,0,0,0,0,0,why)
}
fn in_island(x:i32,z:i32)->bool{x>=-24 and x<24 and z>=-24 and z<24}
fn open_sea(x:i32,z:i32)->bool{in_island(x,z) and wet(x,z) and top(x,z)<sea() and prop(x,z)==0}
// 航线平行于屏幕横轴。遇到半岛、栈桥和造物，从近岸向外找通航水道。
fn shipping_lane(i:i32)->i32{
    let u=clamp(i,-10,10)
    for n in 8..14{if open_sea(n+u,n-u) {return n}}
    13
}
fn sail_x(i:i32)->i32{shipping_lane(i)+clamp(i,-10,10)}
fn sail_z(i:i32)->i32{shipping_lane(i)-clamp(i,-10,10)}
fn afloat(x:i32,z:i32)->bool{in_island(x,z) and wet(x,z) and top(x,z)<sea()}
fn drift(x:i32,z:i32,nx:i32,nz:i32,id:i32)->bool{
    if not open_sea(nx,nz) {return false}
    if in_island(x,z) and prop(x,z)==id {clear(x,z)}
    plant(nx,nz,id)
    true
}


// 活动角色相对于当前图纸独立编号，允许多件叠在相同的格子上。
fn actor(key:i32,x:i32,y:i32,z:i32,id:i32,scale:i32=140,ms:i32=380){
    ink(30,key,x,y,z,id,scale,ms,"")
}
fn retire(key:i32){ink(26,key,0,0,0,0,0,0,"")}
fn touched_actor()->i32{read_cell(28,0,0,0)}
fn actor_x(key:i32)->i32{read_cell(29,key,0,0)}
fn actor_y(key:i32)->i32{read_cell(30,key,0,0)}
fn actor_z(key:i32)->i32{read_cell(31,key,0,0)}
fn actor_pic(key:i32)->i32{read_cell(32,key,0,0)}
fn score(label:Text,value:i32=0,goal:i32=0){ink(27,value,goal,0,0,0,0,0,label)}
fn bubble(x:i32,y:i32,z:i32,message:Text){ink(28,x,y,z,0,0,0,0,message)}
fn chime(tone:i32=1){ink(29,tone,0,0,0,0,0,0,"")}


// 专属方向键。fn on_pad() 每次收到一个虚拟按键，其他回调中 pad() 固定为 0。
// 左、上、右、下、主动作 (空格) 分别是 1..5。等距投影下屏幕方向对应的 XZ 步长。
fn pad()->i32{read_cell(92,0,0,0)}
fn pad_x()->i32{
    let b=pad()
    if b==1 or b==2 {-1}else if b==3 or b==4 {1}else{0}
}
fn pad_z()->i32{
    let b=pad()
    if b==1 or b==4 {1}else if b==2 or b==3 {-1}else{0}
}

// 会长的指尖仅指岛上的格子，永远不会读入窗口外坐标或输入的文字。
fn pointing()->bool{read_cell(33,0,0,0)!=0}
fn cursor_x()->i32{read_cell(34,0,0,0)}
fn cursor_y()->i32{read_cell(35,0,0,0)}
fn cursor_z()->i32{read_cell(36,0,0,0)}
fn minute()->i32{read_cell(37,0,0,0)}
fn day()->i32{read_cell(38,0,0,0)}

// fn on_edit() 中读取本作品未处理的最近一批手工改动。由脚本造成的改动不会递归触发。
fn edits()->i32{read_cell(39,0,0,0)}
fn edit_x(i:i32)->i32{read_cell(40,i,0,0)}
fn edit_y(i:i32)->i32{read_cell(41,i,0,0)}
fn edit_z(i:i32)->i32{read_cell(42,i,0,0)}
fn edit_kind(i:i32)->i32{read_cell(43,i,0,0)}
fn edit_before(i:i32)->i32{read_cell(44,i,0,0)}
fn edit_after(i:i32)->i32{read_cell(45,i,0,0)}

// 其他作品的活动角色只读。本次回调内序号稳定，跨回调可按原画号或位置重新查找。
fn neighbours()->i32{read_cell(46,0,0,0)}
fn neighbour_x(i:i32)->i32{read_cell(47,i,0,0)}
fn neighbour_y(i:i32)->i32{read_cell(48,i,0,0)}
fn neighbour_z(i:i32)->i32{read_cell(49,i,0,0)}
fn neighbour_pic(i:i32)->i32{read_cell(50,i,0,0)}
fn clearance(x:i32,z:i32,extra:i32=1)->i32{
    let obstacle=prop(x,z)
    let floor_y=max(sea(),top(x,z))
    clamp(floor_y+extra+if obstacle>0{1+art_h(obstacle)/11}else{0},-8,23)
}

fn follow_cursor(key:i32,pic:i32,above:i32=2,percent:i32=160,ms:i32=320){
    if pointing(){
        let x=cursor_x()
        let z=cursor_z()
        actor(key,x,clearance(x,z,above),z,pic,percent,ms)
    }
}


// 真实体素贴图。底纹来自原有手绘砖，继续用 stamp / pixel / row 补画。
fn tile_art(id:i32,base:i32,wall:bool=false,dye:i32=-1){
    canvas(id,20,if wall {12}else{20})
    stamp(-2*clamp(base,1,63)-if wall {1}else{0},0,0)
    if dye>=0 {wash(dye)}
}
fn material(name:Text,upper:i32,wall:i32=0)->i32{
    ink(38,upper,wall,0,0,0,0,0,name)
    read_cell(88,0,0,0)
}
// 将手绘零件等比居中，适用于不同尺寸的顶面、侧面或自绘画布。
fn decal(id:i32,size:i32=16){
    let dst=read_cell(91,0,0,0)
    let width=art_w(dst)
    let height=art_h(dst)
    let n=clamp(size,1,min(width,height))
    let w=art_w(id)
    let h=art_h(id)
    let span=max(1,max(w,h))
    let dx=max(1,(n*w+span/2)/span)
    let dy=max(1,(n*h+span/2)/span)
    fit(id,(width-dx)/2,(height-dy)/2,dx,dy)
}
fn hatch(color:i32,pitch:i32=7,width:i32=2,reverse:bool=false){
    ink(39,color,pitch,width,if reverse {1}else{0},0,0,0,"")
}
fn material_top(m:i32)->i32 {read_cell(89,m,0,0)}
fn material_side(m:i32)->i32 {read_cell(90,m,0,0)}
