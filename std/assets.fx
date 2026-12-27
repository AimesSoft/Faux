// 宿主按挂载顺序提供只读包。只在初始化入口读取，路径使用 / 分隔。
module std.assets : sim

extern fn pack_count() -> i32
extern fn pack_name(pack: i32) -> Text
extern fn pack_digest(pack: i32) -> Text
extern fn path_count(pack: i32) -> i32
extern fn pack_path(pack: i32, index: i32) -> Text

// 0 成功，1 不存在，2 路径非法，3 编码错误，4 不在初始化阶段。
extern fn asset_status(pack: i32, path: Text, utf8: bool) -> i32
extern fn asset_text(pack: i32, path: Text) -> Text
extern fn asset_bytes(pack: i32, path: Text) -> [u8]

struct TextAsset { status: i32, text: Text }
struct ByteAsset { status: i32, bytes: [u8] }

fn read_text(pack: i32, path: Text) -> TextAsset {
    TextAsset { status: asset_status(pack, path, true), text: asset_text(pack, path) }
}

fn read_bytes(pack: i32, path: Text) -> ByteAsset {
    ByteAsset { status: asset_status(pack, path, false), bytes: asset_bytes(pack, path) }
}
