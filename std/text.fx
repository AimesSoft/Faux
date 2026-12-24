module std.text : any

extern fn Text.codes(self: Text) -> [i32]
extern fn text_from_codes(codes: [i32]) -> Text
fn Text.len(self: Text) -> i32 { self.codes().len() }
