// 版本和变更编码为可保存的文本。查询及影响报告使用发布工具的 JSON 结构。
// 检查失败返回含 error 的对象。请求提交到当前工作，工作结束后才能采用。
module std.program : sim
extern fn current_program() -> Text
extern fn inspect_definition(id: Text) -> Text
// 对指定字段采样接下来 1 到 256 次成功提交的变化，0 清除。在本次工作提交后开始。
extern fn observe_field(id: Text, limit: i32) -> Text
// 当前工作所用实现的展开帧、锚点和子句来源。
extern fn inspect_frames(region: Text) -> Text
extern fn build_change(edits: Text) -> Text
// body 是 inspect_definition 中 editableBody 对象的 JSON。以目标声明为词法环境复查。
extern fn revise_definition(id: Text, body: Text) -> Text
extern fn patch_integer(id: Text, target: Text, site: Text, operation: Text, value: i32) -> Text
extern fn analyze_change(change: Text) -> Text
extern fn request_adoption(change: Text) -> i64
// migration 为与发布工具一致的操作数组。变换函数在工作结算后对最新数据执行。
extern fn request_migration(change: Text, migration: Text) -> i64
extern fn adoption_result(request: i64) -> Text
/// 工作提交后释放该编号的结果。等待中的申请仍会尝试采用，释放后查询返回 Unknown。
extern fn forget_result(request: i64)
// 从结构化结果中取 JSON Pointer 指向的值；文本直接返回，其余值返回 JSON。
extern fn read_property(document: Text, pointer: Text) -> Text
/// 按数组顺序合并绑定到本工作版本的变更，检查整批依赖和组合。失败时返回含 error 的对象。
extern fn compose_changes(changes: [Text]) -> Text
/// 按当前工作版本检查编辑数组。返回变更、影响与候选定义，名称为空时查候选目录。冲突时返回错误和可选位置，不申请采用。
extern fn preview_edits(edits:Text, name:Text) -> Text
/// 把任意文本编码成一个 JSON 字符串，可用于替换名称或文本字面量。
extern fn quote_text(content: Text) -> Text
/// 用一个 JSON 值替换文档中已有的 JSON Pointer 位置，返回新文档。失败时返回含 error 的对象，不改程序。
extern fn replace_property(document: Text, pointer: Text, value: Text) -> Text
