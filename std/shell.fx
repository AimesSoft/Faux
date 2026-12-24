// 外壳提供的服务。模组拿不到这里没有声明的系统能力。
module std.shell : sim

extern struct SaveSlot
/// 针对某一个存档槽发的票。只能在 `with` 块里持有并往下传。
extern unique struct SaveTicket
extern struct WorldSnapshot

extern fn SaveSlot.custom(path: Text) -> SaveSlot
/// 取下当前的全部状态，供存档使用。
extern fn snapshot() -> WorldSnapshot
extern fn save_ticket(slot: SaveSlot) -> SaveTicket
/// 发出存档请求。请求在帧提交之后由外壳履行；槽与票对不上则不履行。
extern fn write_save(ticket: own SaveTicket, slot: SaveSlot, state: WorldSnapshot)
