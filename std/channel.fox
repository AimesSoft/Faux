// 宿主提供有序输入。每次发送都需在当前步取得并消耗一张票。
module std.channel : sim

struct ChannelEvent {
    peer: i32
    channel: i32
    sequence: i64
    status: i32
    data: [u8]
}

extern unique struct ChannelTicket
extern fn channel_available(peer: i32, channel: i32) -> bool
extern fn channel_ticket(peer: i32, channel: i32) -> ChannelTicket
extern fn send_message(ticket: own ChannelTicket, data: [u8])
