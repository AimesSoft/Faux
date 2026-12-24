#if os(macOS) || targetEnvironment(simulator)
import Foundation

func verify() throws {
    let engine = Engine()
    func send(_ message: String) throws -> [String: Any] {
        let reply = try engine.request(message)
        let state = try JSONSerialization.jsonObject(with: Data(reply.utf8)) as! [String: Any]
        precondition(state["errors"] == nil, "编译或请求失败：\(state["errors"]!)")
        return state
    }
    func hasReef(_ state: [String: Any]) -> Bool {
        let registries = state["registries"] as! [String: Any]
        return (registries["Reefs"] as! [String: Any])["deep_filter"] != nil
    }
    let base = try send(#"{"op":"load","enabled":[]}"#)
    precondition(!hasReef(base))
    let advanced = try send(#"{"op":"step","frames":3}"#)
    precondition(advanced["frame"] as? Int == 3)
    print("本体：第 0 → 3 帧，无深滤礁")
    let modded = try send(#"{"op":"load","enabled":["deepcurrent","symbiosis"]}"#)
    precondition(modded["frame"] as? Int == 0 && hasReef(modded))
    print("深流、共生：重开回到第 0 帧，工具注册表出现深滤礁")
    let saved = try send(#"{"op":"step","inputs":[{"type":"Command","value":{"Save":["第一格"]}}]}"#)
    let log = saved["log"] as! [String]
    precondition(log.contains { $0.contains("已存档到「第一格」") })
    print("存档输入：\(log.joined(separator: "；"))")
    _ = try send(#"{"op":"load","enabled":["stormage","buggy"]}"#)
    let stopped = try send(#"{"op":"step","frames":10000}"#)
    let fault = stopped["fault"] as! [String: Any]
    precondition(fault["module"] as? String == "buggy")
    let retry = try send(#"{"op":"retry"}"#)
    precondition((retry["fault"] as! NSDictionary).isEqual(to: fault) && retry["frame"] as? Int == stopped["frame"] as? Int)
    print("故障：停在第 \(stopped["frame"]!) 帧，\(fault)，重试未越过故障帧")
    let checked = try send(#"{"op":"verify"}"#)
    print("FAUX_VERIFY_OK \(checked)")
}
#endif
